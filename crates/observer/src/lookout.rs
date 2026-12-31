//! A net under a running recording: an input of ours can end the app or lead out of it, and then the Home Screen shows, or
//! Spotlight with the last search of `open_app`. The recorder knows nothing of that. What comes up without an input of ours is the
//! user's own and stays in the file, so between two inputs nothing is looked at.

use std::sync::Weak;
use std::sync::atomic::Ordering::SeqCst;

use phone::{Frame, VideoState};

use super::*;

/// What an input of ours brings up shows by then, its picture's way to this PC included. A guess with room, not measured.
const COMES: Duration = Duration::from_secs(1);
/// So long after an input it is looked further: what took longer than that would be cut from its last look on.
const LATE: Duration = crate::covers::OURS;
/// As long as one input follows the other the screen is looked at this often.
const EACH: Duration = Duration::from_secs(1);
/// And this often once it is due.
const DUE: Duration = Duration::from_millis(200);
const STEP: Duration = Duration::from_millis(20);
/// The recording ends if nobody can tell for so long after an input what shows.
const NOBODY_KNOWS: Duration = Duration::from_secs(5);

pub(crate) const LED_OUT: &str = "The Home Screen, Spotlight or the app switcher came up after an input of this server: the app has ended, or that input led out of it. It is cut from there";

const UNSURE: &str = "For 5 seconds after an input it couldn't be told whether the app still showed. It is cut from before that";

fn ticks(d: Duration) -> u64 {
    capture::qpc::us_to_ticks(d.as_micros() as f64) as u64
}

fn dark(f: &Frame) -> bool {
    f.thumb().0.iter().all(|y| *y < 24)
}

/// Whether it looks at all: the video stands still already, or, for tests only, our own way led to the Home Screen.
pub(crate) fn looks_now(u: &Unit) -> bool {
    u.may_record() && !(u.cfg.past_home() && lock(&u.app).is_none())
}

/// Looks until this recording ends.
pub(crate) fn start(u: &Arc<Unit>, seconds: u32) {
    let nth = u.lookout.fetch_add(1, SeqCst) + 1;
    u.home_ended.store(false, SeqCst);
    u.app_sure.fetch_max(capture::qpc::qpc(), SeqCst);
    let w = Arc::downgrade(u);
    let run = move || {
        let _ = pipe::guarded(|| look_out(&w, nth, seconds));
    };
    if let Err(e) = std::thread::Builder::new().name("recording-look".into()).spawn(run) {
        tracing::warn!("nobody looks for the Home Screen during this recording: {e}");
    }
}

/// Whether what shows now can come from our last input: nobody has looked since what came after it.
pub(crate) fn can_be_ours(u: &Unit) -> bool {
    u.app_sure.load(SeqCst) < capture::qpc::qpc().saturating_sub(ticks(u.last_input().elapsed())) + ticks(COMES)
}

fn look_out(w: &Weak<Unit>, nth: u64, seconds: u32) {
    // `seen`: up to which input the app was there after it
    let (mut up, mut seen) = (false, None::<Instant>);
    // an input waits for a look, the last look, and since when nobody can tell
    let (mut waits, mut looked, mut unsure) = (false, Instant::now(), None::<Instant>);
    loop {
        std::thread::sleep(STEP);
        // not held while waiting: the unit may go away
        let Some(u) = w.upgrade() else { return };
        if u.eyes.recording().is_none() || u.lookout.load(SeqCst) != nth {
            return;
        }
        // before anything else is asked: an input that comes from here on is for the next round
        let (now, at) = (capture::qpc::qpc(), Instant::now());
        if !up && now >= u.ends_at.load(SeqCst) {
            up = true;
            u.time_is_up(seconds);
        }
        // the video stands still already, and what our own input led to is no surprise
        if !looks_now(&u) {
            (waits, unsure) = (false, None);
            continue;
        }
        let input = u.last_input();
        if seen == Some(input) {
            (waits, unsure) = (false, None);
            u.app_sure.fetch_max(now, SeqCst);
            continue;
        }
        if !waits {
            (waits, looked) = (true, at);
        }
        let over = at.saturating_duration_since(input) >= COMES;
        let late = at.saturating_duration_since(input) >= LATE;
        if looked.elapsed() < if over { DUE } else { EACH } {
            continue;
        }
        let Some(f) = u.eyes.latest() else { continue };
        looked = Instant::now();
        // nothing private shows on black, and nothing says whether the app is still there: the next look has to
        if u.eyes.state() == VideoState::Black || dark(&f) {
            u.app_sure.fetch_max(now, SeqCst);
            continue;
        }
        // no names to compare with are no reason
        let known = lock(&u.home).as_ref().is_some_and(|h| !h.is_empty());
        // Spotlight and the switcher end it from in there
        let covered = u.unasked_cover(&f);
        if !u.may_record() {
            continue;
        }
        // an app that opens, or the app switcher: that is known a moment later
        if u.may_be_cards() {
            continue;
        }
        let shows = if covered.is_err() { None } else if known { u.home_shows(&f).ok().flatten() } else { Some(false) };
        match shows {
            Some(true) => {
                // before the recording is gone: whoever is about to act has to find one of the two
                u.home_ended.store(true, SeqCst);
                u.cut_recording(u.app_sure.load(SeqCst), LED_OUT);
                return;
            }
            Some(false) => {
                unsure = None;
                u.app_sure.fetch_max(now.saturating_sub(ticks(COMES)), SeqCst);
                if late {
                    seen = Some(input);
                }
            }
            None if unsure.get_or_insert_with(Instant::now).elapsed() >= NOBODY_KNOWS => {
                u.cut_recording(u.app_sure.load(SeqCst), UNSURE);
                return;
            }
            None => {}
        }
    }
}
