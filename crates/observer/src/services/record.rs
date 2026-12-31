//! Recording the screen.

use std::sync::atomic::Ordering::SeqCst;

use phone::{Limits, Order, Private, Recorded};
use proto::wire::Image;

use super::*;
use crate::awake::Phone;
use crate::unit::{Ended, Recording, WENT_OFF};
use crate::saved;

const LONGEST: u32 = 2 * 60 * 60;
/// The look-out ends it when its time is up. Without one the recorder does, so much later.
const GRACE: u32 = 10;
/// A cut writes over what was private and closes the file: moments, but a disk can be slow.
const CLOSES: Duration = Duration::from_secs(20);

fn told(r: Recorded) -> Result<Answer> {
    let tenth = |s: f64| (s * 10.0).round() / 10.0;
    let mut notes = Vec::new();
    if let Some(why) = &r.ended {
        notes.push(format!("It had ended before: {why}"));
    }
    if r.renamed {
        notes.push("Another file has got the name you gave meanwhile, so this one has the name under `file`".into());
    }
    if !r.hidden.is_empty() {
        notes.push("In the times under `hidden` something private may have been on the screen, and the video stands still".into());
    }
    let mut v = json!({ "recording": false, "file": r.file, "seconds": tenth(r.seconds), "megabytes": tenth(r.bytes as f64 / 1e6) });
    if !r.hidden.is_empty() {
        v["hidden"] = json!(r.hidden.iter().map(|h| [tenth(h.0), tenth(h.1)]).collect::<Vec<_>>());
    }
    let mut images = Vec::new();
    if let Some(s) = r.strip {
        v["moments"] = json!(s.times.iter().map(|t| tenth(*t)).collect::<Vec<_>>());
        images.push(Image { mime: "image/jpeg".into(), width: s.width, height: s.height, data: s.jpeg.into() });
    }
    if !notes.is_empty() {
        v["note"] = json!(notes.join(". "));
    }
    Ok(Answer { images, ..answer(v)? })
}

impl Core {
    /// Also when it ended by itself: `stop` would give its place on the disk away.
    fn not_of_another(&self, ask: &Ask, u: &Unit) -> Result<()> {
        match &*lock(&u.record) {
            Some(r) if !self.here.owns(ask.client, r.client, &r.name) => Err(Error::new(Code::PhoneBusy, format!("{} records this phone, and only it can stop that. It ends by itself when that client leaves, or after the time it was given", r.name))),
            _ => Ok(()),
        }
    }

    fn mine(&self, ask: &Ask, e: Option<&Ended>) -> bool {
        e.and_then(|e| e.of.as_ref()).is_some_and(|r| self.here.owns(ask.client, r.client, &r.name))
    }

    /// A recording never holds an app that is blocked for whoever records, also when the user has opened it, and also when that
    /// client has let the phone go. Asked several times a second.
    pub(crate) fn not_on_video(&self, u: &Arc<Unit>) {
        let of = lock(&u.record).as_ref().map(|r| r.client).filter(|_| u.eyes.recording().is_some());
        let Some(client) = of else {
            // an agent that has let the phone go left the log to its recording
            if u.log_for_record.swap(false, SeqCst) && u.controlled_by().is_none() {
                if !self.watched.load(SeqCst) {
                    u.front.stop();
                }
                u.leave_app();
            }
            return;
        };
        if !self.cfg.blocked.in_force() {
            return;
        }
        u.log_for_record.store(true, SeqCst);
        u.front.start(Some(u.clone()));
        let now = capture::qpc::qpc();
        if self.barred_app(client, u).is_err() {
            u.blocked_app_came();
        } else {
            u.unbarred.fetch_max(now, SeqCst);
        }
    }

    /// For the next answer to the client whose recording ended without it, once.
    pub(crate) fn recording_news(&self, ask: &Ask, u: &Unit) -> Option<String> {
        let mut r = lock(&u.recorded);
        if !self.mine(ask, r.as_ref()) {
            return None;
        }
        let e = r.as_mut().filter(|e| e.news)?;
        e.news = false;
        let why = e.what.as_ref().map_or_else(|e| Some(e.detail.as_str()), |r| r.ended.as_deref())?;
        Some(format!("Your recording of this phone ended: {why}. `record` with `stop` gives the file"))
    }

    pub(crate) fn record(&self, ask: &Ask, named: Option<&str>, cmd: RecordCmd) -> Result<Answer> {
        let u = self.choose(ask.client.id, named)?;
        // one that ended by itself
        u.end_recording(None);
        match cmd {
            RecordCmd::Start { to, audio, seconds, frames } => {
                let bad = |why: &str| Err(Error::new(Code::BadRequest, why));
                let seconds = seconds.unwrap_or(Limits::default().seconds);
                if !(1..=LONGEST).contains(&seconds) {
                    return bad("`seconds` is 1 to 7200");
                }
                if frames.is_some_and(|n| !(2..=6).contains(&n)) {
                    return bad("`frames` is 2 to 6");
                }
                let to = saved::place(&to, &["mp4"], winbase::local_now())?;
                // whoever has the phone would be in it, and could do nothing more that shows Spotlight or the Home Screen
                let _lease = u.take(ask.client, false, &self.trace)?;
                self.poke();
                self.not_of_another(ask, &u)?;
                self.screen_ready(&u)?;
                if audio && u.transfers.load(Relaxed) > 0 {
                    return Err(Error::new(Code::NotPermitted, "Recording with sound restarts the USB connection, and a file transfer is running: let it finish first"));
                }
                u.picture(ask.cancelled)?;
                // nobody acts meanwhile
                let _turn = u.my_turn(ask.cancelled)?;
                // of the one before
                u.log_for_record.store(false, SeqCst);
                u.may_look()?;
                if u.code.any() {
                    return Err(Error::new(Code::NotPermitted, "Nothing is recorded yet: a one-time code was typed, and for 10 minutes it may still show and would be on the video. Start the recording later"));
                }
                self.barred(ask.client.id, &u)?;
                // only over an app that `open_app` brought up and nothing has led away from: Spotlight, the Home Screen and
                // what follows a failed opening are none
                if u.private.load(Relaxed) || u.spotlight.load(Relaxed) || lock(&u.app).is_none() {
                    return Err(Error::new(Code::NotPermitted, "Nothing is recorded yet: Spotlight or the Home Screen may be showing, with private things on them. Bring the app up with `open_app` first, then start the recording"));
                }
                if u.home_shows(&u.picture(ask.cancelled)?)? != Some(false) {
                    return Err(Error::new(Code::NotPermitted, "Nothing is recorded yet: the Home Screen or Spotlight shows, or it can't be told whether one does. Bring the app up with `open_app` first, then start the recording"));
                }
                if u.masked() {
                    return Err(Error::new(Code::NotPermitted, "Not sure that Spotlight and the app switcher are closed, and they show private things: send `home` or `open_app` first"));
                }
                self.may_change(&u)?;
                let w = Arc::downgrade(&u);
                // without the unit nobody knows
                let gone = Private { from: 0, until: None, count: u64::MAX };
                let private = move || w.upgrade().map_or(Some(gone), |u| u.last_private());
                let v = Arc::downgrade(&u);
                let sure = move || v.upgrade().map_or(0, |u| u.fine_until());
                // one that ended by itself, and nobody asked for it. That of another client is none of this one's business
                let last = {
                    let mut r = lock(&u.recorded);
                    if self.mine(ask, r.as_ref()) { r.take() } else { None }
                };
                u.unbarred.store(capture::qpc::qpc(), SeqCst);
                u.app_sure.store(capture::qpc::qpc(), SeqCst);
                u.ends_at.store(u64::MAX, SeqCst);
                let order = Order { audio, limits: Limits { seconds: seconds + GRACE, ..Limits::default() }, private: Some(Arc::new(private)), sure: Some(Arc::new(sure)), film: frames.unwrap_or(0) };
                if let Err(e) = u.eyes.record(&to, order) {
                    if let Some(l) = last {
                        lock(&u.recorded).get_or_insert(l);
                    }
                    return Err(e);
                }
                let of = Recording { client: ask.client.id, name: ask.client.name.clone() };
                *lock(&u.record) = Some(of.clone());
                // it can have ended by now
                if let Some(e) = lock(&u.recorded).as_mut().filter(|e| e.of.is_none()) {
                    e.of = Some(of);
                }
                if let Err(e) = self.may_change(&u) {
                    // the word came just then, and may have found nothing to end
                    u.stop_recording(crate::hold::ENDED);
                    return Err(e);
                }
                let left = seconds as f64 - u.eyes.recording().unwrap_or_default();
                u.ends_at.store(capture::qpc::qpc() + capture::qpc::us_to_ticks(left.max(0.0) * 1e6) as u64, SeqCst);
                crate::lookout::start(&u, seconds);
                let meanwhile = if u.cfg.past_home() { "While Spotlight or the app switcher may show, the video stands still" } else { "Until then, what could show Spotlight, the app switcher or notifications is refused, `home` and `open_app` included. If a step of yours ends the app or leads out of it to the Home Screen, that ends it" };
                let mut note = format!("It ends by itself after {seconds} s, or when you leave. {meanwhile}. What the user opens on the iPhone meanwhile is on the video, and so are other apps, questions and notifications. If the user doesn't know that yet, tell them now: for anything private they press DROP or have you stop the recording first. `stop` can take a few seconds: the last moment is checked for that first");
                if self.cfg.blocked.in_force() && !u.front.is_open() {
                    note += ". Without the cable a blocked app can't always be noticed, and could be on the video: tell the user that, too";
                }
                if audio {
                    note += ". Sound needed a restart of the screen capture, which took a few seconds. The phone itself may be silent while it is recorded";
                }
                match last.map(|l| l.what) {
                    Some(Ok(r)) => note += &format!(". The recording before this one was never fetched with `stop`: {}, {:.1} s. It had ended: {}", r.file.display(), r.seconds, r.ended.as_deref().unwrap_or("by itself")),
                    Some(Err(e)) => note += &format!(". The recording before this one is lost: {}", e.detail),
                    None => {}
                }
                answer(json!({ "recording": true, "file": to, "note": note }))
            }
            RecordCmd::Stop => {
                self.not_of_another(ask, &u)?;
                u.home_ended.store(false, SeqCst);
                // Until when was the phone proven to be on? Nobody may have noticed yet that it was locked, and what came after
                // that could be its lock screen. No lock is held, as it has to answer first
                // The picture of now goes in first: after the answer it would be too late for it
                u.eyes.record_now();
                // what comes from here on isn't wanted any more
                let at = capture::qpc::qpc().min(u.ends_at.load(SeqCst));
                u.judge_recording(at);
                let proof = u.eyes.recording().map(|_| u.awake.proven_on());
                if let Some((Phone::Off | Phone::Unknown, until)) = proof {
                    u.cut_recording(until.min(at), WENT_OFF);
                }
                let end = Instant::now() + CLOSES;
                loop {
                    {
                        let _e = lock(&u.ends);
                        let before = {
                            let mut r = lock(&u.recorded);
                            if u.eyes.recording().is_none() && self.mine(ask, r.as_ref()) { r.take() } else { None }
                        };
                        let what = match (before, &proof) {
                            (Some(e), _) => e.what,
                            // one that has ended by itself meanwhile is closed, and was fine until then
                            (None, Some((Phone::Open, until))) if u.eyes.recording().is_some() => u.eyes.record_end_before(at.min(*until)),
                            (None, _) => u.eyes.record_end(),
                        };
                        // none runs, and yet it is somebody's: it is just being cut and closed
                        let closing = what.as_ref().is_err_and(|e| e.code == Code::BadRequest) && lock(&u.record).is_some();
                        if !closing || Instant::now() > end {
                            *lock(&u.record) = None;
                            return told(what?);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            RecordCmd::Status => {
                let s = u.eyes.recording();
                let ended = lock(&u.recorded).as_ref().and_then(|e| e.what.as_ref().map_or_else(|e| Some(e.detail.clone()), |r| r.ended.clone())).filter(|_| s.is_none());
                answer(json!({ "recording": s.is_some(), "seconds": s, "ended": ended, "stands_still": s.is_some().then(|| !u.may_record()) }))
            }
        }
    }
}
