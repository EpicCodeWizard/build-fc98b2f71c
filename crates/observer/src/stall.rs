//! A picture that stands still although the phone goes on. A still screen sends no pictures either, so the age of the last one
//! says nothing: what tells the two apart is our own pointer, see `exec/stalled.rs`.

use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

use proto::*;

use crate::lock;
use crate::unit::Unit;

#[derive(Default)]
pub(crate) struct Stall(Mutex<State>);

#[derive(Default)]
struct State {
    /// The pointer moved and no picture showed it. Holds until capture was started anew.
    on: bool,
    /// The Bluetooth connection on which capture was started anew for that, and the pointer was not seen since.
    renewed: Option<u64>,
}

impl Stall {
    pub fn is_on(&self) -> bool {
        lock(&self.0).on
    }

    /// The pointer was seen to move.
    pub fn over(&self) {
        *lock(&self.0) = State::default();
    }
}

/// The words for a picture that may be an old one, as for mirroring over Wi-Fi.
const MAYBE: &str = "so its screen may have changed";

impl Unit {
    pub(crate) fn picture_stalled(&self) -> Error {
        let link = self.connection();
        let mut s = lock(&self.stall.0);
        s.on = true;
        if s.renewed == Some(link) || !self.has_cable_picture() {
            // a new picture came and the pointer is not on it either: then it is the pointer
            return Error::new(Code::PictureStalled, format!("The pointer was moved, and no picture from the iPhone shows it, {MAYBE} or the pointer doesn't get there. Call `setup` with action `repair`"));
        }
        Error::new(Code::PictureStalled, format!("The pointer was moved, and no new picture came from the iPhone, {MAYBE}. Look with `screen`: that starts the picture anew"))
    }

    /// Mirroring over Wi-Fi can't be started again from here, and says by itself when nothing comes.
    fn has_cable_picture(&self) -> bool {
        self.host.scan().iter().any(|s| s.udid == self.udid && s.cable && !s.wireless)
    }

    /// Before a picture is used: capture ends if the last one could not be trusted, and the next `wake` starts it.
    pub(crate) fn renew_stalled_picture(&self) -> Result<()> {
        if !self.stall.is_on() || !self.has_cable_picture() {
            return Ok(());
        }
        if self.transfers.load(Relaxed) > 0 {
            return Err(Error::new(Code::PictureStalled, format!("No new pictures come from the iPhone, {MAYBE}. Starting the picture anew would break the file copy that is running: look again when that is done")));
        }
        let link = self.connection();
        {
            let mut s = lock(&self.stall.0);
            // somebody else was faster
            if !std::mem::take(&mut s.on) {
                return Ok(());
            }
            s.renewed = Some(link);
        }
        tracing::warn!("capture: the pointer moved and no picture showed it, so capture is started anew");
        if self.eyes.recording().is_some() {
            self.stop_recording("No new pictures came from the iPhone");
        }
        self.eyes.stop();
        Ok(())
    }
}
