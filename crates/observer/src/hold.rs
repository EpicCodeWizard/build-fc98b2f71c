//! What `pause` and `stop` hold back. Paused means "hands off my phone": whoever says it wants to use the phone, or wants it left
//! as it is. So nothing that changes the phone goes on, whatever way it takes, and nothing that keeps what the user does there
//! meanwhile: no recording and no network capture. What only reads stays open, as the picture does: lists, notifications, logs,
//! and copies from the phone, which leave it as it was.

use std::sync::atomic::Ordering::Relaxed;

use proto::wire::Call;
use proto::*;

use crate::unit::Unit;
use crate::{Ask, Core, lock, paused};

/// Told by `record` when it is asked for the file.
pub(crate) const ENDED: &str = "Control was paused on this PC";

/// No arm for "all others" on purpose: whoever adds a call has to decide here.
pub(crate) fn held_back(call: &Call) -> bool {
    match call {
        Call::Phones(_) | Call::Screen(_) | Call::Diagnose { .. } | Call::CheckUp { .. } => false,
        // `done` alone gives the phone back: it lets go, and nothing keeps it awake any more
        Call::Batch(a) if matches!(&a.actions[..], [Action { what: Do::Done, .. }]) => false,
        // also one that only looks: it takes the phone and moves the pointer
        Call::Batch(_) => true,
        Call::Setup(a) => match a.action {
            SetupAction::Status | SetupAction::Select => false,
            SetupAction::Next | SetupAction::Repair | SetupAction::Forget | SetupAction::Wireless | SetupAction::Cable => true,
        },
        Call::Apps { cmd, .. } => match cmd {
            AppsCmd::List { .. } | AppsCmd::Wait { .. } | AppsCmd::Ask { .. } | AppsCmd::Note { .. } => false,
            AppsCmd::Install { .. } | AppsCmd::Uninstall { .. } => true,
        },
        Call::Notifications { cmd, .. } => match cmd {
            NotificationsCmd::List { .. } | NotificationsCmd::Wait { .. } | NotificationsCmd::Code { .. } => false,
            // without a yes it only counts
            NotificationsCmd::Clear { confirm, .. } => *confirm,
            NotificationsCmd::Perform { .. } => true,
        },
        Call::Device { cmd, .. } => match cmd {
            DeviceCmd::Info { .. } | DeviceCmd::Jobs | DeviceCmd::LastBatch | DeviceCmd::Battery | DeviceCmd::Storage | DeviceCmd::Orientation => false,
            DeviceCmd::UsbMode { .. } | DeviceCmd::Reboot { .. } | DeviceCmd::ShutDown { .. } | DeviceCmd::Sleep | DeviceCmd::PostNotification { .. } => true,
        },
        Call::Logs { cmd, .. } => match cmd {
            LogsCmd::System { .. } | LogsCmd::CrashList { .. } | LogsCmd::Crash { .. } | LogsCmd::CrashPull { .. } => false,
            LogsCmd::Packets { .. } => true,
        },
        Call::Files { cmd, .. } => match cmd {
            FilesCmd::List { .. } | FilesCmd::Pull { .. } => false,
            FilesCmd::Push { .. } | FilesCmd::Delete { .. } => true,
        },
        Call::Record { cmd, .. } => match cmd {
            RecordCmd::Status | RecordCmd::Stop => false,
            RecordCmd::Start { .. } => true,
        },
        Call::Media { cmd, .. } => match cmd {
            MediaCmd::Get => false,
            MediaCmd::Play { .. } | MediaCmd::Pause | MediaCmd::Next { .. } | MediaCmd::Previous { .. } | MediaCmd::Volume { .. } => true,
        },
        // they lie on this PC, and run as a batch
        Call::Scripts { .. } => false,
    }
}

/// The phone a call names. None: it names none, or is about none.
pub(crate) fn named(call: &Call) -> Option<&str> {
    match call {
        Call::Batch(a) => a.phone.as_deref(),
        Call::Screen(a) => a.phone.as_deref(),
        Call::Setup(a) => a.phone.as_deref(),
        Call::Apps { phone, .. } | Call::Notifications { phone, .. } | Call::Device { phone, .. } | Call::Logs { phone, .. } | Call::Files { phone, .. } | Call::Record { phone, .. } | Call::Media { phone, .. } | Call::Diagnose { phone } => phone.as_deref(),
        Call::CheckUp { phone } => Some(phone),
        Call::Phones(_) | Call::Scripts { .. } => None,
    }
}

impl Unit {
    /// By a pause for all phones, or for this one.
    pub(crate) fn is_paused(&self) -> bool {
        self.paused_alone.load(Relaxed) || self.halt.get().is_some_and(|h| h[0].load(Relaxed))
    }

    /// The error of that.
    pub(crate) fn pause_said(&self) -> Error {
        if self.halt.get().is_some_and(|h| h[0].load(Relaxed)) {
            return paused();
        }
        let name = self.called();
        Error::new(Code::ControlPaused, format!("The user paused control of '{name}' on this PC, and only they can end that: don't go on with it, and don't take another iPhone in its place")).user(format!("To go on, run `iphone-mcp resume \"{name}\"` in a terminal"))
    }
}

impl Core {
    /// Only these are paused, whatever was paused before. By id, or by name.
    pub(crate) fn pause_only(&self, phones: &[String]) {
        let units: Vec<_> = lock(&self.units).values().cloned().collect();
        *lock(&self.paused_ones) = phones.to_vec();
        for u in units {
            let on = self.is_among(&u, phones);
            if !u.paused_alone.swap(on, Relaxed) && on {
                self.approvals.withdraw_for(&u.udid);
                u.let_go();
                u.brings_no_more();
                if u.eyes.recording().is_some() {
                    // closing the file may take a moment, and whoever paused waits for this
                    let _ = std::thread::Builder::new().name("end-recording".into()).spawn(move || u.stop_recording(ENDED));
                }
            }
        }
    }

    pub(crate) fn is_among(&self, u: &Unit, phones: &[String]) -> bool {
        !phones.is_empty() && phones.iter().any(|p| p.eq_ignore_ascii_case(&u.udid) || p.eq_ignore_ascii_case(&u.called()))
    }

    /// Asked again right before something is changed: the word can come while a call gets ready.
    pub(crate) fn may_change(&self, u: &Unit) -> Result<()> {
        if u.is_paused() {
            return Err(u.pause_said());
        }
        if self.stopping.load(Relaxed) || self.retired.load(Relaxed) {
            return Err(Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC, so nothing was changed"));
        }
        Ok(())
    }

    /// Looked at between the pieces of a copy.
    pub(crate) fn ends_now(&self, ask: &Ask, u: &Unit) -> bool {
        (ask.cancelled)() || self.may_change(u).is_err()
    }

    /// Why a copy to the phone ended in the middle: the user's word and what became of the copy.
    pub(crate) fn blame_hold(&self, u: &Unit, e: Error) -> Error {
        match self.may_change(u) {
            Err(why) if e.code == Code::Cancelled => Error { detail: format!("{}. {}", why.detail, e.detail), ..why },
            _ => e,
        }
    }
}
