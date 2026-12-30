//! What went wrong, as one plain sentence, and whether a new connection can cure it.

use std::io::ErrorKind;

use idevice::afc::errors::AfcError;
use idevice::installation_proxy::InstallationProxyError;
use idevice::usbmuxd::errors::UsbmuxdError;
use idevice::IdeviceError;
use proto::{Code, Error};

pub(crate) enum Fail {
    /// The connection went away or can't be made now: a capture restart, or the phone was unplugged.
    Lost(Error),
    Final(Error),
}

impl Fail {
    pub fn error(self) -> Error {
        match self {
            Fail::Lost(e) | Fail::Final(e) => e,
        }
    }
}

/// What helps whoever has the wrong one. Nothing is guessed: another app's data could be behind a similar ID.
pub(crate) const EXACT: &str = "Signing can put something in front of the ID of an app that isn't from the App Store: `apps` with `list` and its name or ID as `query` shows the real one.";

pub(crate) fn error(code: Code, detail: impl Into<String>) -> Error {
    Error::new(code, detail)
}

pub(crate) fn bad(detail: impl Into<String>) -> Error {
    error(Code::BadRequest, detail)
}

/// The phone answered, and asking again gives the same answer.
pub(crate) fn refused(detail: impl Into<String>) -> Error {
    Error { retryable: false, ..error(Code::DeviceError, detail) }
}

pub(crate) fn garbled() -> Fail {
    Fail::Final(error(Code::DeviceError, "The iPhone sent an answer this server could not read."))
}

pub(crate) fn timed_out() -> Fail {
    Fail::Final(error(Code::DeviceError, "The iPhone did not answer in time."))
}

pub(crate) fn not_trusted() -> Error {
    error(Code::NotTrusted, "The iPhone does not trust this PC.").user("Unlock the iPhone, tap Trust and enter the passcode.")
}

pub(crate) fn locked() -> Error {
    error(Code::PhoneLocked, "The iPhone is locked.").user("Unlock the iPhone.")
}

fn unplugged() -> Error {
    Error { retryable: true, ..error(Code::NoPhone, "The iPhone is not connected by USB.") }
}

pub(crate) fn mux_down() -> Fail {
    Fail::Lost(Error { retryable: true, ..error(Code::PhoneNotReady, "The USB link to the iPhone is not running.") })
}

pub(crate) fn dropped() -> Error {
    error(Code::DeviceError, "The connection to the iPhone dropped.")
}

pub(crate) fn no_service() -> Error {
    refused("This iPhone does not offer that service.")
}

impl From<Error> for Fail {
    fn from(e: Error) -> Fail {
        Fail::Final(e)
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Fail {
        match e.kind() {
            // what tokio-rustls and the frame guard report for bytes that make no sense
            ErrorKind::InvalidData => garbled(),
            _ => Fail::Lost(dropped()),
        }
    }
}

impl From<IdeviceError> for Fail {
    fn from(e: IdeviceError) -> Fail {
        use IdeviceError as I;
        let e = match e {
            I::Socket(e) => return e.into(),
            I::NoEstablishedConnection | I::SessionInactive | I::NotificationProxyDeath => return Fail::Lost(dropped()),
            I::DeviceNotFound | I::Usbmuxd(UsbmuxdError::BadDevice) => return Fail::Lost(unplugged()),
            I::Usbmuxd(UsbmuxdError::ConnectionRefused) => return Fail::Lost(error(Code::DeviceError, "The iPhone refused a connection.")),
            I::InvalidHostID | I::PairingDialogResponsePending | I::UserDeniedPairing => not_trusted(),
            I::PasswordProtected | I::DeviceLocked => locked(),
            I::Timeout => return timed_out(),
            I::Afc(e) => afc(e),
            I::ApplicationVerificationFailed(_) => refused("The iPhone did not accept the app's signature: it is not signed for this phone."),
            I::InstallationProxy(InstallationProxyError::OperationFailed(why)) => refused(format!("The iPhone could not do that with the app: {why}.")),
            I::UnknownErrorType(why) => match why.as_str() {
                "PasswordProtected" => locked(),
                "InvalidService" => no_service(),
                "NotPaired" | "InvalidPairRecord" | "MissingHostID" => not_trusted(),
                _ => refused(format!("The iPhone reported an error: {why}.")),
            },
            I::GetProhibited => refused("The iPhone does not give out that value."),
            _ => return garbled(),
        };
        Fail::Final(e)
    }
}

pub(crate) fn afc(e: AfcError) -> Error {
    use AfcError::*;
    match e {
        ObjectNotFound => bad("There is no such file on the iPhone."),
        ObjectIsDir => bad("That is a folder, not a file."),
        ObjectExists => bad("There is already a file with that name on the iPhone."),
        DirNotEmpty => bad("That folder is not empty."),
        PermDenied => refused("The iPhone does not allow access to that path."),
        NoSpaceLeft => refused("The iPhone is full."),
        InvalidArg => bad("The iPhone does not accept that path."),
        ObjectBusy => error(Code::DeviceError, "The iPhone is using that file."),
        e => error(Code::DeviceError, format!("The iPhone's file service failed: {e}.")),
    }
}

pub(crate) fn place(what: &str, e: winbase::place::Fail) -> Error {
    use winbase::place::Fail as F;
    match e {
        F::Bad(why) => bad(why),
        F::Refused(why) => error(Code::NotPermitted, why),
        F::Io(e) => local(what, e),
    }
}

/// A file on this PC.
pub(crate) fn local(what: &str, e: std::io::Error) -> Error {
    let why = match e.kind() {
        ErrorKind::NotFound => "it does not exist".into(),
        ErrorKind::AlreadyExists => "a file with that name already exists".into(),
        ErrorKind::PermissionDenied => "access was denied".into(),
        _ => e.to_string(),
    };
    bad(format!("Could not {what} on this PC: {why}."))
}
