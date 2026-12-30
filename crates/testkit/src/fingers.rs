//! Fingers that stay down, by the same code that moves a real phone's: its reports arrive on the simulated screen.

use bt::hid::EncodedReport;
use input::{Hand, Sink, Tuning};

use super::*;

/// The radio between that code and the screen.
struct Air(Weak<Shared>);

/// The touch that these reports make.
#[derive(Default)]
pub(super) struct Touch {
    from: Option<(f32, f32)>,
    /// So far that iOS sees it move.
    away: bool,
}

impl Touch {
    pub(super) fn is_down(&self) -> bool {
        self.from.is_some()
    }
}

impl Sink for Air {
    fn send(&self, r: EncodedReport) -> Result<()> {
        let sim = Sim(self.0.upgrade().ok_or_else(lost)?);
        if sim.0.bluetooth_lost.load(Relaxed) {
            return Err(lost());
        }
        if r.report_id == bt::hid::usage::REPORT_ID_TOUCH {
            return sim.glass(&r);
        }
        if r.report_id != bt::hid::usage::REPORT_ID_MOUSE || sim.0.asleep.swap(false, Relaxed) || sim.0.ignored.load(Relaxed) {
            return Ok(());
        }
        let v = |i: usize| u16::from_le_bytes([r.payload[i], r.payload[i + 1]]) as f64 / bt::hid::report_map::ABS_MAX as f64;
        let down = r.payload[0] == 1;
        // the reports are for the upright phone
        let turns = sim.state().ui.rotation % 4;
        let p = (0..turns).fold((v(1), v(3)), |(x, y), _| (1.0 - y, x));
        let numb = if sim.takes_mice() && !sim.0.raw.load(Relaxed) { 0.0 } else { NUMB };
        let (w, h) = sim.state().ui.size();
        let p = ((p.0 as f32 * w).clamp(0.0, w - 1.0), (p.1 as f32 * h).clamp(0.0, h - 1.0));
        let q = sim.touch(p);
        let mut s = sim.state();
        let effect: Effect = match (s.touch.from, down) {
            (None, true) => {
                s.touch = Touch { from: Some(p), away: false };
                s.held = Some(Instant::now());
                Box::new(move |u| u.down(q))
            }
            (Some(a), true) => {
                s.touch.away |= (p.0 - a.0).hypot(p.1 - a.1) >= numb;
                let away = s.touch.away;
                Box::new(move |u| {
                    u.point(p, 0.001);
                    if away {
                        u.drag_to(q);
                    }
                })
            }
            (Some(_), false) => {
                s.touch = Touch::default();
                s.held = None;
                Box::new(Ui::up)
            }
            (None, false) => Box::new(move |u| u.point(p, 0.001)),
        };
        let at = Instant::now() + sim.0.cfg.timing.react;
        s.queue.push_back((at, effect));
        s.last_input = Instant::now();
        Ok(())
    }

    fn ready(&self) -> bool {
        self.0.upgrade().is_some_and(|s| !s.bluetooth_lost.load(Relaxed))
    }

    fn touches(&self) -> bool {
        self.0.upgrade().is_some_and(|s| s.touches.load(Relaxed))
    }

    fn interval(&self) -> Option<Duration> {
        None
    }

    fn attach(&self, _: bool) -> Result<()> {
        Ok(())
    }
}

impl Sim {
    fn glass(&self, r: &EncodedReport) -> Result<()> {
        let v = |i: usize| u16::from_le_bytes([r.payload[i], r.payload[i + 1]]) as f32 / bt::hid::touch::TOUCH_MAX as f32;
        let mut s = self.state();
        let (w, h) = s.ui.size();
        let at: Vec<_> = (0..*r.payload.last().unwrap_or(&0) as usize).filter(|i| r.payload[i * 6] & 1 == 1).map(|i| (v(i * 6 + 2) * w, v(i * 6 + 4) * h)).collect();
        // one that is lost is lost until it lifts
        if self.0.numb.load(Relaxed) {
            let up = at.is_empty() && s.lost_touch;
            s.lost_touch = !at.is_empty();
            self.0.numb.store(!up, Relaxed);
            return Ok(());
        }
        let due = Instant::now() + self.0.cfg.timing.react;
        s.queue.push_back((due, Box::new(move |u| u.fingers(&at))));
        s.last_input = Instant::now();
        Ok(())
    }

    pub(super) fn hand(&self) -> &Hand {
        let h = self.0.hand.get_or_init(|| {
            let m = self.0.cfg.model;
            let t = Tuning { wake: Duration::from_millis(5), ..Tuning::for_screen((m.w * m.scale) as u32, (m.h * m.scale) as u32) };
            Hand::new(Arc::new(Air(Arc::downgrade(&self.0))), t)
        });
        h.set_rotation(self.0.rotation.load(Relaxed));
        h
    }

    /// A finger is kept down, so nothing else may be sent.
    pub(super) fn holding(&self) -> bool {
        self.0.hand.get().is_some_and(Hand::holding)
    }

    /// Lets go of a finger that is kept down, as the phone's own code does. False: there is none.
    pub(super) fn quiet(&self) -> bool {
        self.holding() && {
            self.0.hand.get().inspect(|h| h.release_all());
            true
        }
    }

    /// One more input, as [`Sim::input`] counts them.
    fn one(&self) -> Result<()> {
        self.send(Duration::ZERO, Vec::new())
    }

    /// Waits until everything that was sent has reached the screen, however slow this PC is.
    pub fn all_arrived(&self) {
        loop {
            let mut s = self.state();
            s.catch_up(Instant::now());
            if s.queue.is_empty() {
                return;
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether this phone listens for characters.
    pub fn take_characters(&self, c: Characters) {
        self.state().characters = c;
    }

    /// What was told about them: on which iOS, and whether they appeared.
    pub fn told_unicode(&self) -> Option<(String, bool)> {
        self.state().unicode.clone()
    }
}

struct SimHold {
    h: Box<dyn Hold>,
    sim: Sim,
}

#[rustfmt::skip]
impl Hold for SimHold {
    fn finger(&self) -> (f64, f64) { self.h.finger() }
    fn left(&self) -> Duration { self.h.left() }
    fn room(&self) -> (f64, f64) { self.h.room() }
    fn by(&mut self, dx_pt: f64, dy_pt: f64) -> Result<()> { self.sim.one()?; self.h.by(dx_pt, dy_pt) }
    fn to(&mut self, p: Point) -> Result<()> { self.sim.one()?; self.h.to(p) }
    fn content(&mut self, pt: f64) -> Result<()> { self.sim.one()?; self.h.content(pt) }
    fn approach(&mut self, pt: f64) -> Result<bool> { self.sim.one()?; self.h.approach(pt) }
    fn followed(&mut self, content_pt: f64) -> bool { self.h.followed(content_pt) }
    fn wait(&self, d: Duration) -> Result<()> { self.h.wait(d) }
    fn lift(self: Box<Self>) -> Result<()> { self.h.lift() }
    fn lift_still(self: Box<Self>) -> Result<()> { self.h.lift_still() }
    fn lift_lost(self: Box<Self>) -> Result<()> { self.h.lift_lost() }
    fn back(self: Box<Self>) -> Result<()> { self.h.back() }
}

impl Fingers for Sim {
    fn hold(&self, p: Point, grip: Grip) -> Result<Box<dyn Hold>> {
        let h = self.hand().hold(p, grip)?;
        self.one()?;
        Ok(Box::new(SimHold { h, sim: self.clone() }))
    }

    fn rows(&self, p: Point, row_pt: f64, rows: i32, most: u32) -> Result<i32> {
        let n = self.hand().rows(p, row_pt, rows, most)?;
        self.one().map(|()| n)
    }

    fn tap_then_drag(&self, p: Point, path: &[Point], hold: Duration, took: Duration) -> Result<()> {
        self.hand().tap_then_drag(p, path, hold, took)?;
        self.one()
    }

    fn carry(&self, p: Point, to: Point, most: Duration, rest: Duration, seen: &mut dyn FnMut() -> Result<Seen>) -> Result<Carried> {
        let r = self.hand().carry(p, to, most, rest, seen)?;
        self.one().map(|()| r)
    }

    fn touches(&self) -> bool {
        self.0.touches.load(Relaxed)
    }

    fn play(&self, way: &[Vec<Point>], every: Duration) -> Result<()> {
        self.one()?;
        self.hand().play(way, every)
    }

    fn characters(&self) -> Characters {
        self.state().characters
    }

    fn try_unicode(&self, s: &str) -> Result<()> {
        if self.characters() != Characters::Taken {
            return Err(Error::new(Code::UntypableText, "The phone doesn't listen for characters. Nothing was typed."));
        }
        self.type_chars(s)
    }

    fn unicode_works(&self, ios: &str, yes: bool) {
        self.state().unicode = Some((ios.into(), yes));
    }

    fn on_ios(&self, ios: &str) {
        let mut s = self.state();
        s.unicode = s.unicode.take().filter(|(v, _)| v == ios);
    }
}
