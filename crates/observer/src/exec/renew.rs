//! Services that iOS dropped are published anew.

use super::*;

impl Exec<'_> {
    /// Drags fall short in the middle of a list when iOS dropped our mice, which it can do at any time while everything
    /// looks normal from here. Publishing the services again brings them back. Once per loss: if that doesn't help,
    /// looking after each drag makes up for it. True when it was done.
    pub(super) fn renew_mouse(&mut self) -> Result<bool> {
        // it only moves the pointer, which opens nothing
        let may_open = std::mem::take(&mut self.may_open);
        let r = self.renew_the_mouse();
        self.may_open = may_open;
        r
    }

    fn renew_the_mouse(&mut self) -> Result<bool> {
        self.u.note_mouse(Mouse::Suspect);
        if self.u.republished.swap(true, Relaxed) {
            return Ok(false);
        }
        let _alone = match self.core.alone_on_air(self.u, self.end, self.ask.cancelled) {
            Err(e) if e.code == Code::PhoneBusy => {
                self.u.republished.store(false, Relaxed);
                self.notes.push("iOS seems to have dropped this PC's mouse. Bluetooth would have to be connected again, but another iPhone is being used: scrolling may fall short until then".into());
                return Ok(false);
            }
            r => r?,
        };
        let t = Instant::now();
        self.hands.release_all();
        self.holding = false;
        self.u.host.restart_advertising()?;
        let end = Instant::now() + self.pace.reconnect;
        while !self.hands.ready() {
            self.check()?;
            if Instant::now() > end {
                return Err(Error::new(Code::BondStale, "The phone did not come back after its Bluetooth services were renewed: call `diagnose`"));
            }
            self.u.host.changed(Duration::from_millis(50));
        }
        self.u.warm(true);
        if !self.see_pointer(end)? {
            // it may just be hard to see. The next turn of the wheel or tap is measured anyway
            self.notes.push("The connection was renewed, but the pointer was not seen: `diagnose` tells whether AssistiveTouch is on".into());
        }
        // a pointer that shows isn't enough: a turn of the wheel that moves something proves the rest
        self.u.note_mouse(Mouse::Unknown);
        self.core.trace.since(Stage::Renew, t);
        self.notes.push(format!("iOS had dropped this PC's mouse, so the Bluetooth connection was renewed in {} ms. Nothing else to do", t.elapsed().as_millis()));
        self.settle()?;
        Ok(true)
    }

    /// Before a finger comes down: whether touches arrive at all these places. If not, Bluetooth is connected again, once per
    /// step, as iOS keeps touches within the size the app had when it connected. Whoever calls this looks again afterwards.
    pub(super) fn reach(&mut self, to: &[Point], size: (u32, u32)) -> Result<()> {
        let f = self.now()?;
        if let Err(e) = self.u.ask_turn(&f) {
            tracing::warn!("not told how the screen is turned: {e:?}");
            // near is right however it is turned, as far as anybody measured
            let far = |p: &Point| p.0 * size.0 as f64 > size.1 as f64 || p.1 * size.1 as f64 > size.0 as f64;
            if to.iter().any(far) || self.u.lies.load(Relaxed) != 0 || self.u.bound() != Bound::Upright {
                return Err(Error { retryable: true, ..Error::new(Code::NotPermitted, "Nothing was pressed: the iPhone didn't say which way its screen is turned, and in a turned app iOS can put a touch elsewhere. Try again, or call `diagnose`") });
            }
        }
        let Some(p) = to.iter().find(|p| self.u.cut(**p, size)) else { return Ok(()) };
        let not = |why: &str| Error::new(Code::NotPermitted, format!("Nothing was sent: the app in front turned since Bluetooth connected, and iOS puts a touch in this part of the screen elsewhere until it connects again. {why}"));
        if self.holding {
            return Err(not("That can't be done while a finger is down: `release` first, then tap or drag there"));
        }
        if self.u.eyes.recording().is_some() {
            return Err(not("That takes some seconds and would show in the recording that is running: stop it first, or tap there once before it starts"));
        }
        // without its word nobody knows what the new connection is good for
        let Some(before) = self.u.quarter().filter(|_| !self.reconnected) else { return self.u.beyond(*p, size) };
        let _alone = match self.core.alone_on_air(self.u, self.end, self.ask.cancelled) {
            Err(e) if e.code == Code::PhoneBusy => return Err(Error { retryable: true, ..not("That would interrupt another iPhone that is being used through this PC just now: try again when it is done") }),
            r => r?,
        };
        self.reconnected = true;
        let (t, had, old) = (Instant::now(), (self.sent, self.sent_at), self.u.connection_now());
        let end = t + self.pace.turn;
        let back = self.connect_again(end, old);
        // the pointer on its way is no input
        (self.sent, self.sent_at) = had;
        self.core.trace.since(Stage::Renew, t);
        self.u.note_mouse(Mouse::Unknown);
        let after = if back? { self.u.quarter() } else { None };
        self.u.bind(after.filter(|q| *q == before));
        let s = t.elapsed().as_secs_f64();
        if after.is_none() {
            return Err(Error::new(Code::BondStale, format!("Nothing was pressed: Bluetooth was connected again for this part of a turned screen, and after {s:.0} s the pointer was not seen to be back, or the iPhone didn't say how it is turned. Look at the screen, then try once more, or call `diagnose`")));
        }
        if after != Some(before) {
            return Err(Error::new(Code::StaleFrame, format!("Nothing was pressed: Bluetooth was connected again for this part of a turned screen in {s:.1} s, and meanwhile the app turned another way. Look at the new image")));
        }
        self.notes.push(format!("The app in front turned since Bluetooth connected, so it was connected again to reach this part of the screen. That took {s:.1} s and is not needed again until the app turns"));
        self.settle()?;
        let f = self.now()?;
        self.u.ask_turn(&f)?;
        self.u.beyond(*p, size_of(&f))
    }

    /// False: the pointer did not show in time.
    fn connect_again(&mut self, end: Instant, old: u64) -> Result<bool> {
        self.hands.release_all();
        self.u.host.restart_advertising()?;
        // the old connection may still say that it listens
        while !(self.hands.ready() && (old == 0 || self.u.connection_now() != old)) {
            self.check()?;
            if Instant::now() > end {
                return Ok(false);
            }
            self.u.host.changed(Duration::from_millis(50));
        }
        self.u.warm(true);
        self.see_pointer(end)
    }

    /// iOS can drop the modifier keys of a keyboard and keep the rest. Publishing the services again cures it, as with
    /// the mice. What was typed stays as it is.
    pub(super) fn renew_keys(&mut self) -> Result<()> {
        let _alone = match self.core.alone_on_air(self.u, self.end, self.ask.cancelled) {
            Err(e) if e.code == Code::PhoneBusy => {
                self.notes.push("iOS ignored Shift, so capitals and signs came out wrong. Bluetooth has to be connected again for that, but another iPhone is being used: correct the text when it is free".into());
                return Ok(());
            }
            r => r?,
        };
        self.hands.release_all();
        self.holding = false;
        self.u.host.restart_advertising()?;
        let end = Instant::now() + self.pace.reconnect;
        while !self.hands.ready() && Instant::now() < end {
            self.check()?;
            self.u.host.changed(Duration::from_millis(50));
        }
        self.u.note_mouse(Mouse::Unknown);
        self.notes.push("iOS ignored Shift, so capitals and signs came out wrong. The Bluetooth connection was renewed; the text was not typed again: correct it".into());
        Ok(())
    }

    /// A new connection's pointer sleeps, and a tap before it woke goes nowhere. So it is moved until it shows. False: it didn't.
    pub(super) fn see_pointer(&mut self, end: Instant) -> Result<bool> {
        let mut at = [(0.93, 0.44), (0.93, 0.56)].into_iter().cycle();
        let mut before = self.now()?;
        let mut tries = 0;
        while Instant::now() < end || tries < 4 {
            tries += 1;
            let Some(p) = at.next() else { break };
            let size = size_of(&before);
            let to = (p.0 as f32 * size.0 as f32, p.1 as f32 * size.1 as f32);
            self.path.go(to);
            // no input of the step that is running: what it expects is compared with the screen after this
            self.send(false, move |h| h.point(p))?;
            let sent = Instant::now();
            let mut over = false;
            while !over {
                over = sent.elapsed() >= self.pace.no_reaction;
                self.pump(Duration::from_millis(50))?;
                let f = self.now()?;
                let near = Some((to, 40.0 * vision::point_scale(size.0, size.1)));
                if f.id() != before.id() && size_of(&f) == size && vision::find_pointer(&before.planes(), &f.planes(), near).is_some() {
                    self.acted = None;
                    return Ok(true);
                }
            }
            before = self.now()?;
        }
        self.acted = None;
        Ok(false)
    }
}
