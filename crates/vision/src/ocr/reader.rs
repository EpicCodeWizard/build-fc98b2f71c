use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use phone::Frame;

use super::{Ocr, TextLine, WindowsOcr};
use crate::{changed_boxes, point_scale, reading_order, Planes, Rect, Thumb};

/// Pictures whose text is kept.
const KEEP: usize = 8;
/// Around a changed box, so letters touching its edge are read whole. In points.
const MARGIN: f32 = 8.0;
/// Reading everything is faster than this many pieces, or this share of the screen.
const MOST_PIECES: usize = 4;
const MOST_SHARE: f32 = 0.5;

const FAILED: &str = "text recognition failed on this picture";

type Lines = Arc<Vec<TextLine>>;

/// The engine, loaded in the background, and the text of recent pictures. A picture that follows
/// one already read only has its changed regions read. Share one per phone.
pub struct Reader {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    /// The engine is there, or a read ended.
    news: Condvar,
}

#[derive(Default)]
struct State {
    engine: Option<Result<Arc<dyn Ocr>, String>>,
    /// Newest last.
    done: VecDeque<Entry>,
    busy: Vec<u64>,
}

struct Entry {
    id: u64,
    lines: Lines,
    /// What the text was read from. Parts that weren't read again keep their old pixels, or a slow
    /// fade would never add up to a change.
    thumb: Arc<Vec<u8>>,
    size: (usize, usize),
}

fn lock(s: &Shared) -> MutexGuard<'_, State> {
    s.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes the picture off the busy list even if the engine panics.
struct Busy<'a>(&'a Shared, u64);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(self.0).busy.retain(|b| *b != self.1);
        self.0.news.notify_all();
    }
}

impl Reader {
    /// Returns at once; the engine loads on its own thread.
    pub fn start(languages: &[&str]) -> Reader {
        let r = Reader { shared: Arc::new(Shared { state: Mutex::default(), news: Condvar::new() }) };
        let (s, l) = (r.shared.clone(), languages.iter().map(|l| l.to_string()).collect::<Vec<_>>());
        let load = move || {
            let l: Vec<&str> = l.iter().map(String::as_str).collect();
            let e = WindowsOcr::new(&l).map(|e| Arc::new(e) as Arc<dyn Ocr>);
            lock(&s).engine = Some(e);
            s.news.notify_all();
        };
        if let Err(e) = std::thread::Builder::new().name("ocr-load".into()).spawn(load) {
            lock(&r.shared).engine = Some(Err(format!("no thread for text recognition: {e}")));
        }
        r
    }

    pub fn with_engine(engine: Arc<dyn Ocr>) -> Reader {
        let state = State { engine: Some(Ok(engine)), ..State::default() };
        Reader { shared: Arc::new(Shared { state: Mutex::new(state), news: Condvar::new() }) }
    }

    /// None while loading, then whether there is an engine.
    pub fn ready(&self) -> Option<Result<(), String>> {
        lock(&self.shared).engine.as_ref().map(|e| e.as_ref().map(|_| ()).map_err(Clone::clone))
    }

    pub fn wait_ready(&self, most: Duration) -> Result<(), String> {
        self.engine(Some(Instant::now() + most)).map(|_| ())
    }

    fn engine(&self, until: Option<Instant>) -> Result<Arc<dyn Ocr>, String> {
        let mut s = lock(&self.shared);
        loop {
            if let Some(e) = &s.engine {
                return e.clone();
            }
            let left = until.map_or(Duration::from_secs(1), |u| u.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Err("text recognition is still loading".into());
            }
            s = self.shared.news.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// The text of `f`, from the cache when it was read before. A second caller waits for the first.
    /// Waits for the engine. Err when there is none, or when it failed on this picture.
    pub fn read(&self, f: &Frame) -> Result<Lines, String> {
        self.read_unless(f, &|| false)?.ok_or_else(|| FAILED.into())
    }

    /// Like [`Reader::read`], but gives up between regions once `cancelled` returns true. For early
    /// work that is worthless when the screen changes again.
    pub fn read_unless(&self, f: &Frame, cancelled: &dyn Fn() -> bool) -> Result<Option<Lines>, String> {
        let engine = self.engine(None)?;
        let id = f.id();
        let base = {
            let mut s = lock(&self.shared);
            loop {
                if let Some(e) = s.done.iter().find(|e| e.id == id) {
                    return Ok(Some(e.lines.clone()));
                }
                if !s.busy.contains(&id) {
                    break;
                }
                if cancelled() {
                    return Ok(None);
                }
                s = self.shared.news.wait_timeout(s, Duration::from_millis(2)).unwrap_or_else(|e| e.into_inner()).0;
            }
            s.busy.push(id);
            s.done.back().map(|e| (e.lines.clone(), e.thumb.clone(), e.size))
        };
        let _busy = Busy(&self.shared, id);

        let now = Thumb::of(&**f);
        let mut thumb = None;
        let mut lines = None;
        if let Some((old, px, size)) = base {
            let boxes = changed_boxes(Thumb { px: &px, width: size.0, height: size.1 }, now);
            if boxes.is_empty() {
                (lines, thumb) = (Some(old), Some(px));
            } else if size == (now.width, now.height) {
                let screen = Rect::new(0.0, 0.0, f.planes().width as f32, f.planes().height as f32);
                if let Some(areas) = areas(boxes, &old, screen, MARGIN * point_scale(f.planes().width, f.planes().height)) {
                    let mut v: Vec<TextLine> = old.iter().filter(|l| !areas.iter().any(|a| touches(a, &l.bounds))).cloned().collect();
                    for a in &areas {
                        match engine.read_unless(&f.planes(), Some(*a), cancelled) {
                            Some(l) => v.extend(l),
                            None => return if cancelled() { Ok(None) } else { Err(FAILED.into()) },
                        }
                    }
                    reading_order(&mut v);
                    let mut t = (*px).clone();
                    areas.iter().for_each(|a| paste(&mut t, now, a));
                    (lines, thumb) = (Some(Arc::new(v)), Some(Arc::new(t)));
                }
            }
        }
        let lines = match lines {
            Some(l) => l,
            None => match engine.read_unless(&f.planes(), None, cancelled) {
                Some(l) => Arc::new(l),
                None => return if cancelled() { Ok(None) } else { Err(FAILED.into()) },
            },
        };
        let thumb = thumb.unwrap_or_else(|| Arc::new(now.px.to_vec()));
        let mut s = lock(&self.shared);
        if s.done.len() == KEEP {
            s.done.pop_front();
        }
        s.done.push_back(Entry { id, lines: lines.clone(), thumb, size: (now.width, now.height) });
        Ok(Some(lines))
    }

    /// Only `area`. From the cache if `f` was read, and not kept.
    pub fn read_area(&self, f: &Frame, area: Rect) -> Result<Vec<TextLine>, String> {
        if let Some(l) = self.cached(f.id()) {
            return Ok(l.iter().filter(|l| area.contains(l.bounds.center())).cloned().collect());
        }
        self.engine(None)?.read_unless(&f.planes(), Some(area), &|| false).ok_or_else(|| FAILED.into())
    }

    /// This area of this picture, read anew whatever is known of it. `read` keeps lines of the picture before where nothing
    /// changed, so what was missed there once stays missing.
    pub fn read_again(&self, f: &Frame, area: Rect) -> Result<Vec<TextLine>, String> {
        self.engine(None)?.read_unless(&f.planes(), Some(area), &|| false).ok_or_else(|| FAILED.into())
    }

    /// The short texts in these places of a picture, one by one and slower. None where nothing certain comes out, and what
    /// comes out still has to be checked: see `ocr/rows.rs`.
    pub fn read_each(&self, p: &Planes, places: &[Rect]) -> Result<Vec<Option<String>>, String> {
        Ok(super::rows::read_each(&*self.engine(None)?, p, places))
    }

    /// Never reads and never waits.
    pub fn cached(&self, frame_id: u64) -> Option<Lines> {
        lock(&self.shared).done.iter().find(|e| e.id == frame_id).map(|e| e.lines.clone())
    }
}

fn touches(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).area() > 0.0
}

/// What to read again: the changed boxes, grown until no old line sticks out of one. None when
/// reading everything is better.
fn areas(boxes: Vec<Rect>, old: &[TextLine], screen: Rect, margin: f32) -> Option<Vec<Rect>> {
    let mut v: Vec<Rect> = boxes.iter().map(|b| b.grow(margin).intersect(&screen)).collect();
    loop {
        let mut grew = false;
        for a in &mut v {
            for l in old {
                if touches(a, &l.bounds) {
                    let u = a.union(&l.bounds.grow(margin / 2.0).intersect(&screen));
                    grew |= u != *a;
                    *a = u;
                }
            }
        }
        let mut i = 0;
        while i < v.len() {
            match (i + 1..v.len()).find(|&j| touches(&v[i], &v[j])) {
                Some(j) => {
                    let o = v.swap_remove(j);
                    v[i] = v[i].union(&o);
                    grew = true;
                }
                None => i += 1,
            }
        }
        if !grew {
            break;
        }
    }
    (v.len() <= MOST_PIECES && v.iter().map(Rect::area).sum::<f32>() < MOST_SHARE * screen.area()).then_some(v)
}

fn paste(to: &mut [u8], from: Thumb, area: &Rect) {
    let Some((x, y, w, h)) = area.scaled(1.0 / 8.0).pixels(from.width, from.height) else { return };
    for r in y..y + h {
        let i = r * from.width + x;
        if let (Some(d), Some(s)) = (to.get_mut(i..i + w), from.px.get(i..i + w)) {
            d.copy_from_slice(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::tests::line;
    use crate::synth::Pic;
    use crate::Planes;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// Reads every dark block as a line named after its shade, and logs the areas asked for.
    #[derive(Default)]
    struct Fake {
        areas: Mutex<Vec<Option<Rect>>>,
        slow: bool,
        calls: AtomicUsize,
    }
    impl Ocr for Fake {
        fn read(&self, p: &Planes, area: Option<Rect>) -> Vec<TextLine> {
            self.calls.fetch_add(1, SeqCst);
            if self.slow {
                std::thread::sleep(Duration::from_millis(40));
            }
            self.areas.lock().unwrap().push(area);
            (0..13)
                .filter_map(|i| {
                    let y = 100 + i * 100;
                    let v = p.y[(y + 20) * p.stride_y + 70];
                    let l = line(&format!("shade{v}"), 60.0, y as f32);
                    (v < 200 && area.is_none_or(|a| a.contains(l.bounds.center()))).then_some(l)
                })
                .collect()
        }
    }

    fn frame(id: u64, rows: &[(usize, u8)]) -> Frame {
        let mut p = Pic::new(640, 1400, 255);
        for (i, v) in rows {
            p.rect(60, 100 + i * 100, 140, 40, *v);
        }
        Arc::new(p.finish(id))
    }
    fn texts(l: &[TextLine]) -> Vec<&str> {
        l.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn only_changes_are_read_again() {
        let e = Arc::new(Fake::default());
        let r = Reader::with_engine(e.clone());
        let l = r.read(&frame(1, &[(0, 0), (3, 50), (9, 90)])).unwrap();
        assert_eq!(texts(&l), ["shade0", "shade50", "shade90"]);
        // the same screen, the same picture
        r.read(&frame(2, &[(0, 0), (3, 50), (9, 90)])).unwrap();
        r.read(&frame(1, &[])).unwrap();
        assert_eq!(e.calls.load(SeqCst), 1);
        let l = r.read(&frame(3, &[(0, 0), (3, 70), (9, 90)])).unwrap();
        assert_eq!(texts(&l), ["shade0", "shade70", "shade90"]);
        let a = e.areas.lock().unwrap()[1].unwrap();
        assert!(a.y > 340.0 && a.bottom() < 500.0, "{a:?}");
        // a line that went away
        assert_eq!(texts(&r.read(&frame(4, &[(0, 0), (9, 90)])).unwrap()), ["shade0", "shade90"]);
        assert_eq!(texts(&r.cached(3).unwrap()), ["shade0", "shade70", "shade90"]);
        // everything changed
        let all: Vec<_> = (0..13).map(|i| (i, 10 + i as u8)).collect();
        r.read(&frame(5, &all)).unwrap();
        assert_eq!(*e.areas.lock().unwrap().last().unwrap(), None);
    }

    #[test]
    fn a_slow_fade_is_read_in_the_end() {
        let e = Arc::new(Fake::default());
        let r = Reader::with_engine(e.clone());
        r.read(&frame(0, &[(4, 255)])).unwrap();
        let mut last = Vec::new();
        for i in 1..=40 {
            last = r.read(&frame(i, &[(4, 255 - 4 * i as u8)])).unwrap().to_vec();
        }
        assert_eq!(last.len(), 1);
    }

    #[test]
    fn two_callers_one_read() {
        let e = Arc::new(Fake { slow: true, ..Fake::default() });
        let r = Reader::with_engine(e.clone());
        let f = frame(1, &[(2, 9)]);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| assert_eq!(r.read(&f).unwrap().len(), 1));
            }
        });
        assert_eq!(e.calls.load(SeqCst), 1);
    }

    #[test]
    fn cancelled_work_leaves_nothing_behind() {
        let r = Reader::with_engine(Arc::new(Fake::default()));
        let f = frame(1, &[(2, 9)]);
        assert_eq!(r.read_unless(&f, &|| true).unwrap(), None);
        assert!(r.cached(1).is_none());
        assert_eq!(r.read(&f).unwrap().len(), 1);
        assert_eq!(r.read_area(&f, Rect::new(0.0, 0.0, 640.0, 200.0)).unwrap(), []);
        assert_eq!(r.read_area(&frame(2, &[(1, 9)]), Rect::new(0.0, 150.0, 640.0, 200.0)).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_read_is_not_kept_as_no_text() {
        struct Broken;
        impl Ocr for Broken {
            fn read(&self, _: &Planes, _: Option<Rect>) -> Vec<TextLine> {
                Vec::new()
            }
            fn read_unless(&self, _: &Planes, _: Option<Rect>, _: &dyn Fn() -> bool) -> Option<Vec<TextLine>> {
                None
            }
        }
        let r = Reader::with_engine(Arc::new(Broken));
        assert_eq!(r.read(&frame(1, &[])).unwrap_err(), FAILED);
        assert!(r.cached(1).is_none());
    }

    #[test]
    fn no_engine_is_an_error() {
        let r = Reader::with_engine(Arc::new(Fake::default()));
        assert_eq!(r.ready(), Some(Ok(())));
        lock(&r.shared).engine = Some(Err("gone".into()));
        assert_eq!(r.read(&frame(1, &[])).unwrap_err(), "gone");
        lock(&r.shared).engine = None;
        assert_eq!(r.ready(), None);
        assert!(r.wait_ready(Duration::from_millis(5)).is_err());
    }
}
