//! Over the cable the phone sends its picture upright even while the app in it lies on its side. Here such a picture is turned
//! by the phone's own word, so that everybody behind this sees a wide one, as over Wi-Fi.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use phone::{Eyes, Frame, Picture, Planes, VideoState, turn_plane};
use proto::Result;

use crate::lock;

/// So many of the last ones are kept, or two looks at one picture would turn it twice.
const KEPT: usize = 4;
/// Without a new word the last one counts for this long, then the picture is shown as it comes.
const SILENT: Duration = Duration::from_secs(1);

pub struct Turning {
    eyes: Arc<dyn Eyes>,
    state: Mutex<State>,
}

struct State {
    quarter: u8,
    asked: Option<Instant>,
    /// When the phone last said it.
    said: Option<Instant>,
    /// Added to the numbers of the pictures: one more after each turn, as the same picture is another one then.
    more: u64,
    /// `(first number, more, quarter)` of each stretch, the newest at the end.
    stretches: VecDeque<(u64, u64, u8)>,
    /// The highest number that came from the phone.
    last: u64,
    made: VecDeque<Arc<Shown>>,
}

struct Shown {
    id: u64,
    of: Frame,
    quarter: u8,
    thumb: OnceLock<Vec<u8>>,
    planes: OnceLock<[Vec<u8>; 3]>,
}

impl Picture for Shown {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        self.of.at()
    }
    fn planes(&self) -> Planes<'_> {
        let p = self.of.planes();
        if self.quarter == 0 {
            return p;
        }
        let (w, h) = (p.width as usize, p.height as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let [y, u, v] = self.planes.get_or_init(|| {
            let turn = |s: &[u8], size, stride| turn_plane(s, size, stride, self.quarter);
            [turn(p.y, (w, h), p.stride_y), turn(p.u, (cw, ch), p.stride_u), turn(p.v, (cw, ch), p.stride_v)]
        });
        Planes { y, u, v, stride_y: h, stride_u: ch, stride_v: ch, width: p.height, height: p.width }
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        let (px, w, h) = self.of.thumb();
        if self.quarter == 0 {
            return (px, w, h);
        }
        (self.thumb.get_or_init(|| turn_plane(px, (w, h), w, self.quarter)), h, w)
    }
    fn turned(&self) -> u8 {
        self.quarter
    }
    fn original(&self) -> Option<Frame> {
        (self.quarter != 0).then(|| self.of.clone())
    }
}

impl Turning {
    pub fn new(eyes: Arc<dyn Eyes>) -> Turning {
        let state = State { quarter: 0, asked: None, said: None, more: 0, stretches: [(0, 0, 0)].into(), last: 0, made: VecDeque::new() };
        Turning { eyes, state: Mutex::new(state) }
    }

    /// Quarter turns of the app by the phone's last word, 0 to 3.
    pub fn quarter(&self) -> u8 {
        lock(&self.state).quarter
    }

    /// Whether nobody asked the phone within `old`. Whoever is told so asks.
    pub fn is_due(&self, old: Duration) -> bool {
        let mut s = lock(&self.state);
        let due = s.asked.is_none_or(|t| t.elapsed() >= old);
        if due {
            s.asked = Some(Instant::now());
        }
        due
    }

    /// The phone's word, or None when it gave none. True: the pictures are turned otherwise from now on.
    pub fn say(&self, quarter: Option<u8>) -> bool {
        let mut s = lock(&self.state);
        let q = match quarter {
            Some(q) => {
                s.said = Some(Instant::now());
                q % 4
            }
            None if s.said.is_some_and(|t| t.elapsed() < SILENT) => return false,
            None => 0,
        };
        let shows = |q: u8| if q % 2 == 1 { q } else { 0 };
        let other = shows(q) != shows(s.quarter);
        s.quarter = q;
        if other {
            s.more += 1;
            let first = s.last + s.more;
            let stretch = (first, s.more, q);
            s.stretches.push_back(stretch);
            if s.stretches.len() > 8 {
                s.stretches.pop_front();
            }
        }
        other
    }

    fn shown(&self, of: Frame) -> Frame {
        let mut s = lock(&self.state);
        s.last = s.last.max(of.id());
        let (more, q) = (s.more, s.quarter);
        s.show(of, more, q)
    }
}

impl State {
    fn show(&mut self, of: Frame, more: u64, quarter: u8) -> Frame {
        let p = of.planes();
        // one that turned along, as over Wi-Fi, is right as it is
        let quarter = if quarter % 2 == 1 && p.width < p.height { quarter } else { 0 };
        if more == 0 && quarter == 0 {
            return of;
        }
        let id = of.id() + more;
        if let Some(m) = self.made.iter().find(|m| m.id == id && m.quarter == quarter) {
            return m.clone();
        }
        let m = Arc::new(Shown { id, of, quarter, thumb: OnceLock::new(), planes: OnceLock::new() });
        self.made.push_back(m.clone());
        if self.made.len() > KEPT {
            self.made.pop_front();
        }
        m
    }
}

impl Eyes for Turning {
    fn wake(&self) -> Result<()> {
        self.eyes.wake()
    }
    fn state(&self) -> VideoState {
        self.eyes.state()
    }
    fn latest(&self) -> Option<Frame> {
        self.eyes.latest().map(|f| self.shown(f))
    }
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        // after a turn the picture that stands still counts as a new one
        let more = lock(&self.state).more;
        self.eyes.newer(id.saturating_sub(more), wait).map(|f| self.shown(f))
    }
    fn recent(&self, id: u64) -> Option<Frame> {
        let (more, quarter) = lock(&self.state).stretches.iter().rev().find(|s| s.0 <= id).map(|s| (s.1, s.2))?;
        let f = self.eyes.recent(id.checked_sub(more)?)?;
        Some(lock(&self.state).show(f, more, quarter))
    }
    fn record_start(&self, to: &Path, audio: bool) -> Result<()> {
        self.eyes.record_start(to, audio)
    }
    fn record_stop(&self) -> Result<(PathBuf, f64)> {
        self.eyes.record_stop()
    }
    fn recording(&self) -> Option<f64> {
        self.eyes.recording()
    }
    fn demo_bar(&self, on: bool) -> Result<()> {
        self.eyes.demo_bar(on)
    }
    fn stop(&self) {
        self.eyes.stop();
    }
}
