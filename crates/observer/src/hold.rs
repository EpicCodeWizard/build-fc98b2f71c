//! What `pause` and `stop` hold back. Paused means "hands off my phone": whoever says it wants to use the phone, or wants it left
//! as it is. So nothing that changes the phone goes on, whatever way it takes, and nothing that keeps what the user does there
//! meanwhile: no recording and no network capture. What only reads stays open, as the picture does: lists, notifications, logs,
//! and copies from the phone, which leave it as it was.

use std::sync::atomic::Ordering::Relaxed;

use proto::wire::Call;
use proto::*;

use crate::{Ask, Core, paused};

/// Told by `record` when it is asked for the file.
pub(crate) const ENDED: &str = "Control was paused on this PC";

/// No arm for "all others" on purpose: whoever adds a call has to decide here.
pub(crate) fn held_back(call: &Call) -> bool {
    match call {
        Call::Phones(_) | Call::Screen(_) | Call::Diagnose { .. } => false,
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

impl Core {
    /// Asked again right before something is changed: the word can come while a call gets ready.
    pub(crate) fn may_change(&self) -> Result<()> {
        if self.paused.load(Relaxed) {
            return Err(paused());
        }
        if self.stopping.load(Relaxed) || self.retired.load(Relaxed) {
            return Err(Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC, so nothing was changed"));
        }
        Ok(())
    }

    /// Looked at between the pieces of a copy.
    pub(crate) fn ends_now(&self, ask: &Ask) -> bool {
        (ask.cancelled)() || self.may_change().is_err()
    }

    /// Why a copy to the phone ended in the middle: the user's word and what became of the copy.
    pub(crate) fn blame_hold(&self, e: Error) -> Error {
        match self.may_change() {
            Err(why) if e.code == Code::Cancelled => Error { detail: format!("{}. {}", why.detail, e.detail), ..why },
            _ => e,
        }
    }
}
