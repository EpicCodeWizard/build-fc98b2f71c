//! A net under a running recording: the Home Screen that comes up without an input of ours, as the user went there or the
//! app has ended. The recorder knows nothing of that, and only the phone could say for certain. What is seen here is no more
//! than its first page, and Spotlight with the last search of `open_app`; nobody may rely on it.

use std::sync::Weak;
use std::sync::atomic::Ordering::SeqCst;

use phone::{Frame, VideoState};

use super::*;
use crate::byhand::Judged;

/// The screen is looked at this often, and at once when more than `STRONG` of it changed.
const EACH: Duration = Duration::from_secs(1);
const STRONG: f32 = 0.35;

pub(crate) const HOME_CAME: &str = "The Home Screen or Spotlight came up without an input of this server: the app has ended, or the user has left it. It is cut from there";

/// What the looks add up to.
#[derive(Default)]
struct Looks {
    unsure: u8,
}

impl Looks {
    /// `shows` as [`Unit::home_shows`] says it. True: the recording has to end.
    fn add(&mut self, shows: Option<bool>) -> bool {
        self.unsure = if shows.is_none() { self.unsure + 1 } else { 0 };
        shows == Some(true) || self.unsure == 2
    }
}

fn strong(a: &Frame, b: &Frame) -> bool {
    let (p, q) = (a.planes(), b.planes());
    let all = (q.width * q.height) as f32;
    (p.width, p.height) != (q.width, q.height) || vision::changed_boxes(vision::Thumb::of(&**a), vision::Thumb::of(&**b)).iter().map(vision::Rect::area).sum::<f32>() > STRONG * all
}

/// Looks until this recording ends.
pub(crate) fn start(u: &Arc<Unit>) {
    let nth = u.lookout.fetch_add(1, SeqCst) + 1;
    u.home_ended.store(false, SeqCst);
    u.app_sure.store(capture::qpc::qpc(), SeqCst);
    let w = Arc::downgrade(u);
    let run = move || {
        let _ = pipe::guarded(|| look_out(&w, nth));
    };
    if let Err(e) = std::thread::Builder::new().name("recording-look".into()).spawn(run) {
        tracing::warn!("nobody looks for the Home Screen during this recording: {e}");
    }
}

fn look_out(w: &Weak<Unit>, nth: u64) {
    let (mut looks, mut last, mut looked, mut judged) = (Looks::default(), 0, None::<(Frame, Instant)>, Judged::default());
    loop {
        // not held while waiting for long: the unit may go away
        let Some(u) = w.upgrade() else { return };
        if u.eyes.recording().is_none() || u.lookout.load(SeqCst) != nth {
            return;
        }
        let new = u.eyes.newer(last, Duration::from_millis(50));
        last = new.as_ref().map_or(last, |f| f.id());
        // the video stands still already, and what our own input led to is no surprise
        if !u.may_record() || u.cfg.past_home() && lock(&u.app).is_none() {
            (looks, looked, judged) = (Looks::default(), None, Judged::default());
            continue;
        }
        let due = looked.as_ref().is_none_or(|(f, at)| at.elapsed() >= EACH || new.as_ref().is_some_and(|n| strong(f, n)));
        let Some(f) = new.or_else(|| u.eyes.latest()).filter(|_| due) else { continue };
        let now = capture::qpc::qpc();
        // no picture, and no names to compare with, are no reason
        let known = lock(&u.home).as_ref().is_some_and(|h| !h.is_empty()) && u.eyes.state() != VideoState::Black;
        let Ok(shows) = (if known { u.home_shows(&f) } else { Ok(Some(false)) }) else { continue };
        let ours = u.still_ours(&f, &mut judged);
        looked = Some((f, Instant::now()));
        if looks.add(shows) {
            // before the recording is gone: whoever is about to act has to find one of the two
            u.home_ended.store(true, SeqCst);
            u.cut_recording(u.app_sure.load(SeqCst), HOME_CAME);
            return;
        }
        if shows == Some(false) && ours && u.eyes.state() != VideoState::Black {
            // in doubt more is cut: from the last time the app was surely there
            u.app_sure.fetch_max(now, SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_unsure_is_not_enough() {
        let mut l = Looks::default();
        assert!(!l.add(None) && !l.add(Some(false)) && !l.add(None) && l.add(None));
        assert!(Looks::default().add(Some(true)));
    }
}
