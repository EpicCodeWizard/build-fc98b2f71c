//! What is refused while the screen is recorded. The recorder writes the phone's own video, so nothing can be left out of it
//! afterwards: what could show the user's searches, other apps or notifications must not come up. Without a recording
//! nothing in here does anything.

use std::sync::atomic::Ordering::SeqCst;

use super::*;

/// Fingers that start so near the top or the bottom, in points, can pull in Notification Center, Control Center or the app
/// switcher. A guess with room: iOS takes its own ones from the outermost 20 to 45.
const EDGE_ZONE: f32 = 60.0;

/// The Home Screen that comes after an input has come in by then. A guess with room, not measured.
const COMES: Duration = Duration::from_millis(300);
/// Pictures come at least this often while something moves. A guess with room.
const QUIET: Duration = Duration::from_millis(120);
/// Without any picture from after an input for so long nothing has changed. That a picture takes longer isn't expected.
const NONE: Duration = Duration::from_millis(1200);
/// A phone that doesn't say when it showed a picture is taken to be so late.
const UNTOLD: Duration = Duration::from_millis(500);
/// And however restless the screen is, it ends.
const MOST: Duration = Duration::from_secs(4);

fn no(why: &str) -> Error {
    Error::new(Code::NotPermitted, format!("Nothing was sent: a recording is running, and {why}. Stop the recording, do this, and start a new one"))
}

fn stopped() -> Error {
    Error::new(Code::NotPermitted, "Nothing was sent: the Home Screen or Spotlight came up after a step of yours while the screen was recorded, so the app has ended or was left. The recording was stopped; `record` with `stop` gives its file")
}

impl Exec<'_> {
    /// Before each action, once the last one has settled.
    pub(super) fn while_recording(&mut self, what: &Do) -> Result<()> {
        if !plan::sends(what) {
            return Ok(());
        }
        if self.u.eyes.recording().is_none() {
            return self.app_still_shows();
        }
        match what {
            Do::AppSwitcher | Do::SystemMenu { item: SystemMenu::AppSwitcher } => return Err(no("this shows the user's other apps")),
            Do::SystemMenu { item: SystemMenu::NotificationCenter | SystemMenu::ControlCenter } => return Err(no("this shows the user's notifications or controls")),
            Do::Type { code_from: Some(_), .. } => return Err(no("the code would be on the video")),
            Do::Type { sensitive: true, .. } => return Err(no("this text would be on the video")),
            // Globe with C, N, A or S: the same by keys
            Do::Key { keys, .. } if plan::Key::of(keys).globe() => return Err(no("the Globe key opens things of the system")),
            _ => {}
        }
        self.app_still_shows()
    }

    /// An action that sends more than one input asks this before each of them: the app can end in between. Nobody can see one
    /// that ends within the last moment before a finger comes down, as long as a picture takes to get here.
    pub(super) fn app_still_shows(&mut self) -> Result<()> {
        // part of the action can be done by now
        let sent = self.sent;
        // `lookout` was quicker. Told once, as the agent still takes the app for the one in front
        // The recording first: whoever ends it says why before it is gone
        let runs = self.u.eyes.recording().is_some();
        let r = if self.u.home_ended.swap(false, SeqCst) {
            Err(stopped())
        // allowed only for tests so far: our own way led to the Home Screen
        } else if !runs || self.u.cfg.past_home() && lock(&self.u.app).is_none() {
            Ok(())
        } else {
            self.app_shows()
        };
        r.map_err(|e| if sent { Error { detail: e.detail.replace("Nothing was sent", "Nothing more was sent"), ..e } } else { e })
    }

    /// Waits until the newest picture shows the phone as it was after our last input, by the time at which the phone showed it: one
    /// that comes late can be from before it, and a still screen sends none.
    fn see_after_input(&mut self) -> Result<()> {
        let sent = self.u.last_input();
        let end = sent.max(Instant::now()) + MOST;
        while Instant::now() < end {
            let Some(f) = self.u.eyes.latest() else { break };
            let taken = f.taken().or_else(|| f.at().checked_sub(UNTOLD)).unwrap_or_else(|| f.at());
            let enough = if taken > sent {
                // the next one would take about as long on its way as this one did
                let late = f.at().saturating_duration_since(taken);
                taken >= sent + COMES || taken.elapsed() >= late + QUIET.max(late)
            } else {
                sent.elapsed() >= NONE
            };
            if enough {
                break;
            }
            self.pump(Duration::from_millis(10))?;
        }
        Ok(())
    }

    fn app_shows(&mut self) -> Result<()> {
        // on the Home Screen a swipe, a tap and even typing can open Spotlight. An app can end by itself and leave it there
        self.see_after_input()?;
        let shows = self.settle_for(self.pace.launch).and_then(|()| self.now()).and_then(|f| self.u.home_shows(&f));
        match shows {
            Ok(Some(false)) => Ok(()),
            Ok(Some(true)) => {
                // whoever went there by hand has that on the video, but no input of ours may open Spotlight on it
                if !crate::lookout::can_be_ours(self.u) {
                    return Err(no("the Home Screen or Spotlight shows, where this could show private things"));
                }
                self.u.cut_recording(self.u.app_sure.load(SeqCst), crate::lookout::LED_OUT);
                self.u.home_ended.store(false, SeqCst);
                Err(stopped())
            }
            Ok(None) => Err(no("it can't be told whether the Home Screen shows, where this could open Spotlight: iOS gives no picture of this screen, or too little of it can be read")),
            Err(e) if matches!(e.code, Code::Cancelled | Code::CaptureLost | Code::PictureStalled) => Err(e),
            Err(e) => Err(no(&format!("what shows could not be checked ({})", e.detail))),
        }
    }

    /// Where a finger goes down that is going to move.
    pub(super) fn finger_from(&mut self, p: Point, size: (u32, u32)) -> Result<()> {
        let (zone, h) = (EDGE_ZONE * vision::point_scale(size.0, size.1), size.1 as f32);
        let y = p.1 as f32 * h;
        let edge = y < zone || y > h - zone;
        if edge {
            // whoever asks for that may mean it
            self.brings = Brings::Cover;
        }
        if edge && self.u.eyes.recording().is_some() { Err(no("a finger from the edge of the screen can open the user's notifications or the app switcher")) } else { Ok(()) }
    }
}
