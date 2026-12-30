//! What is refused while the screen is recorded. The recorder writes the phone's own video, so nothing can be left out of it
//! afterwards: what could show the user's searches, other apps or notifications must not come up. Without a recording
//! nothing in here does anything.

use std::sync::atomic::Ordering::SeqCst;

use super::*;

/// Fingers that start so near the top or the bottom, in points, can pull in Notification Center, Control Center or the app
/// switcher. A guess with room: iOS takes its own ones from the outermost 20 to 45.
const EDGE_ZONE: f32 = 60.0;

/// After an input, until the pictures show the phone as it was at its end: capture and decoding take some of that, and a screen
/// that stands still sends nothing, so the picture at hand can be from before. A guess with room, not measured.
const SHOWS: Duration = Duration::from_millis(200);

fn no(why: &str) -> Error {
    Error::new(Code::NotPermitted, format!("Nothing was sent: a recording is running, and {why}. Stop the recording, do this, and start a new one"))
}

fn stopped() -> Error {
    Error::new(Code::NotPermitted, "Nothing was sent: the Home Screen or Spotlight came up while the screen was recorded, so the app has ended or was left. The recording was stopped; `record` with `stop` gives its file")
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
        let r = if self.u.home_ended.swap(false, SeqCst) {
            Err(stopped())
        // allowed only for tests so far: our own way led to the Home Screen
        } else if self.u.eyes.recording().is_none() || self.u.cfg.past_home() && lock(&self.u.app).is_none() {
            Ok(())
        } else {
            self.app_shows()
        };
        r.map_err(|e| if sent { Error { detail: e.detail.replace("Nothing was sent", "Nothing more was sent"), ..e } } else { e })
    }

    fn app_shows(&mut self) -> Result<()> {
        // on the Home Screen a swipe, a tap and even typing can open Spotlight. An app can end by itself and leave it there
        while !self.u.idle_for(SHOWS) {
            self.pump(Duration::from_millis(10))?;
        }
        let now = capture::qpc::qpc();
        let shows = self.settle_for(self.pace.launch).and_then(|()| self.now()).and_then(|f| self.u.home_shows(&f));
        match shows {
            Ok(Some(false)) => {
                self.u.app_sure.fetch_max(now, SeqCst);
                Ok(())
            }
            Ok(Some(true)) => {
                self.u.cut_recording(self.u.app_sure.load(SeqCst), crate::lookout::HOME_CAME);
                self.u.home_ended.store(false, SeqCst);
                Err(stopped())
            }
            Ok(None) => Err(no("it can't be told whether the Home Screen shows, where this could open Spotlight: iOS gives no picture of this screen, or too little of it can be read")),
            Err(e) if matches!(e.code, Code::Cancelled | Code::CaptureLost | Code::PictureStalled) => Err(e),
            Err(e) => Err(no(&format!("what shows could not be checked ({})", e.detail))),
        }
    }

    /// Where a finger goes down that is going to move.
    pub(super) fn finger_from(&self, p: Point, size: (u32, u32)) -> Result<()> {
        if self.u.eyes.recording().is_none() {
            return Ok(());
        }
        let (zone, h) = (EDGE_ZONE * vision::point_scale(size.0, size.1), size.1 as f32);
        let y = p.1 as f32 * h;
        if y < zone || y > h - zone { Err(no("a finger from the edge of the screen can open the user's notifications or the app switcher")) } else { Ok(()) }
    }
}
