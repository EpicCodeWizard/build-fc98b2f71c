//! The PC's half of an LE pairing. iOS starts pairing when it reads an encrypted characteristic, but
//! Windows completes it only if someone answers: a toast the user may never see, or this. Without
//! an answer the request dies after 30 s and the phone drops the PC from its list again.

use windows::core::{Ref, HSTRING};
use windows::Devices::Enumeration::{
    DeviceInformationCustomPairing, DeviceInformationPairing, DevicePairingKinds, DevicePairingProtectionLevel,
    DevicePairingRequestedEventArgs, DevicePairingResultStatus as Status,
};
use windows::Devices::Bluetooth::BluetoothLEDevice;
use windows::Foundation::TypedEventHandler;

/// Just Works, showing a code, comparing codes. Never entering one: an iPhone shows none.
const OFFERED: DevicePairingKinds = DevicePairingKinds(1 | 2 | 8);

fn fail(e: windows::core::Error) -> String {
    format!("Bluetooth pairing: {e}")
}

/// Requests a phone starts go to this process, not to Windows' toast. False: Windows refused.
pub fn take_inbound() -> Result<bool, String> {
    DeviceInformationPairing::TryRegisterForAllInboundPairingRequests(OFFERED).map_err(fail)
}

/// The `DevicePairingKinds` in which both sides show the same code: the only one that tells which phone it is.
pub const COMPARE: u32 = 8;

/// Answers every ceremony with one device while it lives; the user confirms on the phone.
pub struct Pairing {
    dev: BluetoothLEDevice,
    custom: DeviceInformationCustomPairing,
    token: i64,
}

impl Pairing {
    /// `asked` gets the ceremony kind and the code to compare, if any, and says whether to accept. It may take a while.
    pub fn new(id: &str, asked: impl Fn(u32, Option<String>) -> bool + Send + Sync + 'static) -> Result<Pairing, String> {
        let dev = crate::devices::open_le(&HSTRING::from(id)).map_err(fail)?;
        let custom = dev.DeviceInformation().and_then(|i| i.Pairing()).and_then(|p| p.Custom()).map_err(fail)?;
        let asked = std::sync::Arc::new(asked);
        let handler = TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(
            move |_, a: Ref<DevicePairingRequestedEventArgs>| {
                if let Some(a) = a.as_ref() {
                    let code = a.Pin().ok().map(|p| p.to_string()).filter(|p| !p.is_empty());
                    let (a, kind, asked, later) = (a.clone(), a.PairingKind().map_or(0, |k| k.0), asked.clone(), a.GetDeferral()?);
                    // without `Accept` Windows refuses it once the deferral ends
                    let answer = move || {
                        if asked(kind, code) {
                            let _ = a.Accept();
                        }
                        let _ = later.Complete();
                    };
                    let _ = std::thread::Builder::new().name("bt-pair-answer".into()).spawn(answer);
                }
                Ok(())
            },
        );
        let token = custom.PairingRequested(&handler).map_err(fail)?;
        Ok(Pairing { dev, custom, token })
    }

    pub fn paired(&self) -> bool {
        crate::devices::le_paired(&self.dev) == Some(true)
    }

    /// Asks the phone to pair. Blocks for up to 30 s: call on an MTA thread, never in a callback.
    pub fn start(&self) -> Result<(), String> {
        let run = |level| self.custom.PairWithProtectionLevelAsync(OFFERED, level)?.join()?.Status();
        let mut r = run(DevicePairingProtectionLevel::EncryptionAndAuthentication);
        if matches!(r, Ok(Status::ProtectionLevelCouldNotBeMet)) {
            r = run(DevicePairingProtectionLevel::Encryption);
        }
        match r.map_err(fail)? {
            Status::Paired | Status::AlreadyPaired => Ok(()),
            s => Err(format!("Bluetooth pairing failed (status {})", s.0)),
        }
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        let _ = self.custom.RemovePairingRequested(self.token);
    }
}

static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One pairing or unpairing at a time on this PC: Windows fails a second one, and removing a bond
/// cancels a pairing that runs. None while another holds it.
pub fn exclusive() -> Option<std::sync::MutexGuard<'static, ()>> {
    use std::sync::TryLockError::*;
    match ONE.try_lock() {
        Ok(g) => Some(g),
        Err(Poisoned(e)) => Some(e.into_inner()),
        Err(WouldBlock) => None,
    }
}
