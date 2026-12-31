//! Recording the screen.

use super::*;
use crate::unit::{Recorded, Recording};

impl Core {
    /// Also when it ended by itself: `stop` would give its place on the disk away.
    fn not_of_another(&self, ask: &Ask, u: &Unit) -> Result<()> {
        match &*lock(&u.record) {
            Some(r) if !self.here.owns(ask.client, r.client, &r.name) => Err(Error::new(Code::PhoneBusy, format!("{} records this phone, and only it can stop that. It ends by itself when that client leaves, or after 30 minutes", r.name))),
            _ => Ok(()),
        }
    }

    pub(crate) fn record(&self, ask: &Ask, named: Option<&str>, cmd: RecordCmd) -> Result<Answer> {
        let u = self.choose(ask.client.id, named)?;
        match cmd {
            RecordCmd::Start { to, audio, .. } => {
                let to = target(&to)?;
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
                u.may_look()?;
                self.barred(ask.client.id, &u)?;
                // only over an app that `open_app` brought up and nothing has led away from: Spotlight, the Home Screen and
                // what follows a failed opening are none
                if u.private.load(Relaxed) || u.spotlight.load(Relaxed) || lock(&u.app).is_none() {
                    return Err(Error::new(Code::NotPermitted, "Nothing is recorded yet: Spotlight or the Home Screen may be showing, with private things on them. Bring the app up with `open_app` first, then start the recording"));
                }
                if u.home_shows(&u.picture(ask.cancelled)?)? != Some(false) {
                    return Err(Error::new(Code::NotPermitted, "Nothing is recorded yet: the Home Screen or Spotlight shows, or it can't be told whether one does. Bring the app up with `open_app` first, then start the recording"));
                }
                self.may_change(&u)?;
                u.eyes.record_start(&to, audio)?;
                *lock(&u.record) = Some(Recording { client: ask.client.id, name: ask.client.name.clone(), since: Instant::now() });
                *lock(&u.recorded) = None;
                if let Err(e) = self.may_change(&u) {
                    // the word came just then, and may have found nothing to end
                    u.stop_recording(crate::hold::ENDED);
                    return Err(e);
                }
                let mut note = String::from("It ends by itself after 30 minutes, or when you leave. Until then, what could show Spotlight, the app switcher or notifications is refused, `home` and `open_app` included, and so is all input once the Home Screen shows. Whatever the user opens by hand is recorded too");
                if audio {
                    note += ". Sound needed a restart of the screen capture, which took a few seconds. The phone itself may be silent while it is recorded";
                }
                answer(json!({ "recording": true, "file": to, "note": note }))
            }
            RecordCmd::Stop => {
                self.not_of_another(ask, &u)?;
                *lock(&u.record) = None;
                let kept = {
                    let mut r = lock(&u.recorded);
                    let mine = u.eyes.recording().is_none() && r.as_ref().is_some_and(|r| self.here.owns(ask.client, r.of.client, &r.of.name));
                    if mine { r.take() } else { None }
                };
                if let Some(Recorded { file, seconds, why, .. }) = kept {
                    return answer(json!({ "recording": false, "file": file, "seconds": seconds, "note": format!("It had ended before: {why}") }));
                }
                let over = u.eyes.recording().is_none();
                let (file, seconds) = u.eyes.record_stop()?;
                let mut a = json!({ "recording": false, "file": file, "seconds": seconds });
                if over {
                    a["note"] = json!("It had ended by itself before: too little room on the disk, a disk that was too slow, or a file of 4 GB");
                }
                answer(a)
            }
            RecordCmd::Status => {
                let s = u.eyes.recording();
                answer(json!({ "recording": s.is_some(), "seconds": s }))
            }
        }
    }
}
