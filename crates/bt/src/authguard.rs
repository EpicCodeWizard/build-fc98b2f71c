//! Answers the classic half's authentication request of our own phones, so Windows shows no "Add
//! a device" toast for them. A phone that bonded over LE pairs its classic half with a numeric
//! comparison of its own. Registered per phone by its classic address; every other device is left
//! to Windows. A refusal says nothing about the phone's keys.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Devices::Bluetooth::*;

/// How long a request waits for the LE bond check before it is answered without it.
const BOND_CHECK_WAIT: Duration = Duration::from_secs(3);
/// After a pairing its new bond may still be settling in Windows' records: no refusal for a
/// missing one this long.
pub const FLOW_SETTLE: Duration = Duration::from_secs(60);
/// A "no LE bond" reading is taken again after this long before it can refuse.
pub const REREAD: Duration = Duration::from_millis(700);
/// The only method accepted. Windows reports Just Works as this too.
pub const NUMERIC_COMPARISON: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Accept,
    Refuse,
}

/// `le_bond`: this PC holds an LE bond with the phone (None: unreadable, no reason to refuse).
/// `in_flow`: the user is pairing it now, or just did, and the bond is being replaced.
/// `hold`: the phone forgot this PC, and nothing may pair on the old records until the repair.
pub fn answer(method: i32, le_bond: Option<bool>, in_flow: bool, hold: bool) -> Answer {
    if method == NUMERIC_COMPARISON && (in_flow || (le_bond != Some(false) && !hold)) {
        Answer::Accept
    } else {
        Answer::Refuse
    }
}

/// The request itself says the phone lost its keys: one that still had them would use them instead
/// of pairing again.
pub fn stale_evidence(method: i32, in_flow: bool, classic_paired: Option<bool>, le_bond: Option<bool>) -> bool {
    method == NUMERIC_COMPARISON && !in_flow && classic_paired == Some(true) && le_bond == Some(true)
}

pub fn in_flow_at(on: bool, ended_ago: Option<Duration>) -> bool {
    on || ended_ago.is_some_and(|d| d < FLOW_SETTLE)
}

struct Phone {
    addr: u64,
    device_id: String,
    hold: AtomicBool,
    stale: Box<dyn Fn() + Send + Sync>,
}

static PHONES: Mutex<Vec<Arc<Phone>>> = Mutex::new(Vec::new());
static FLOW: Mutex<(bool, Option<Instant>)> = Mutex::new((false, None));

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Setup's pairing step begins or ends.
pub fn flow(on: bool) {
    let mut f = lock(&FLOW);
    if f.0 && !on {
        f.1 = Some(Instant::now());
    }
    f.0 = on;
}

fn in_flow() -> bool {
    let f = lock(&FLOW);
    in_flow_at(f.0, f.1.map(|t| t.elapsed()))
}

/// Answers for one phone until dropped.
pub struct AuthGuard {
    phone: Arc<Phone>,
    handle: isize,
}

impl AuthGuard {
    /// `classic`: the phone's classic address, from lockdown. `device_id`: its LE bond. `stale` is
    /// called when a request is evidence that the phone forgot this PC (`stale::Event::ClassicRequest`).
    pub fn start(classic: u64, device_id: &str, stale: impl Fn() + Send + Sync + 'static) -> Result<AuthGuard, String> {
        let info = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            Address: BLUETOOTH_ADDRESS { Anonymous: BLUETOOTH_ADDRESS_0 { ullLong: classic } },
            ..Default::default()
        };
        let phone = Arc::new(Phone { addr: classic, device_id: device_id.into(), hold: AtomicBool::new(false), stale: Box::new(stale) });
        lock(&PHONES).push(phone.clone());
        let mut handle = 0;
        // SAFETY: both pointers outlive the call; the callback is a plain fn that gets no pointer from us
        let rc = unsafe { BluetoothRegisterForAuthenticationEx(Some(&info), &mut handle, Some(on_auth), None) };
        let guard = AuthGuard { phone, handle };
        if rc != 0 || handle == 0 {
            return Err(format!("Windows did not register the Bluetooth authentication handler (error {rc})"));
        }
        Ok(guard)
    }

    /// Accept nothing: the phone forgot this PC and the repair did not start yet.
    pub fn hold(&self, on: bool) {
        self.phone.hold.store(on, Ordering::SeqCst);
    }
}

impl Drop for AuthGuard {
    fn drop(&mut self) {
        lock(&PHONES).retain(|p| !Arc::ptr_eq(p, &self.phone));
        if self.handle != 0 {
            // SAFETY: the handle came from BluetoothRegisterForAuthenticationEx and is released once
            let _ = unsafe { BluetoothUnregisterAuthentication(self.handle) };
        }
    }
}

/// Reads Windows' records on its own thread: the stack waits for the answer.
fn le_bond(phone: &Arc<Phone>) -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = phone.clone();
    std::thread::Builder::new()
        .name("bt-auth-bond".into())
        .spawn(move || {
            let _ = tx.send(crate::bond::is_bonded(&p.device_id));
        })
        .ok()?;
    rx.recv_timeout(BOND_CHECK_WAIT).ok().flatten()
}

/// Runs on the Bluetooth stack's thread and answers before it returns. False: left to Windows.
unsafe extern "system" fn on_auth(_: *const core::ffi::c_void, params: *const BLUETOOTH_AUTHENTICATION_CALLBACK_PARAMS) -> windows::core::BOOL {
    // SAFETY: the stack passes a valid pointer for the duration of the call, or null
    let Some(p) = (unsafe { params.as_ref() }) else { return false.into() };
    // SAFETY: both union views are plain bytes of the same address
    let addr = unsafe { p.deviceInfo.Address.Anonymous.ullLong } & 0xFFFF_FFFF_FFFF;
    let Some(phone) = lock(&PHONES).iter().find(|q| q.addr == addr).cloned() else { return false.into() };
    let (method, flow) = (p.authenticationMethod.0, in_flow());
    let mut bond = if flow { None } else { le_bond(&phone) };
    if bond == Some(false) {
        // one reading can catch Windows rewriting its records
        std::thread::sleep(REREAD);
        bond = le_bond(&phone);
    }
    let accept = answer(method, bond, flow, phone.hold.load(Ordering::SeqCst)) == Answer::Accept;
    if !flow && bond == Some(true) {
        let _ = std::thread::Builder::new().name("bt-auth-stale".into()).spawn(move || {
            if stale_evidence(method, flow, crate::classic::is_paired(addr), bond) {
                (phone.stale)();
            }
        });
    }
    let mut resp = BLUETOOTH_AUTHENTICATE_RESPONSE { bthAddressRemote: p.deviceInfo.Address, authMethod: p.authenticationMethod, negativeResponse: u8::from(!accept), ..Default::default() };
    if accept {
        // SAFETY: a numeric comparison request carries Numeric_Value
        let value = unsafe { p.Anonymous.Numeric_Value };
        resp.Anonymous = BLUETOOTH_AUTHENTICATE_RESPONSE_0 { numericCompInfo: BLUETOOTH_NUMERIC_COMPARISON_INFO { NumericValue: value } };
    }
    // SAFETY: `resp` outlives the call
    let rc = unsafe { BluetoothSendAuthenticationResponseEx(None, &resp) };
    tracing::info!(accept, method, ?bond, rc, "classic pairing request answered");
    true.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY: i32 = 1;
    const PASSKEY: i32 = 5;

    #[test]
    fn a_phone_with_an_le_bond_is_accepted() {
        assert_eq!(answer(NUMERIC_COMPARISON, Some(true), false, false), Answer::Accept);
        assert_eq!(answer(NUMERIC_COMPARISON, None, false, false), Answer::Accept, "unreadable records are no reason to refuse");
        assert_eq!(answer(NUMERIC_COMPARISON, Some(false), false, false), Answer::Refuse);
        assert_eq!(answer(NUMERIC_COMPARISON, Some(false), true, false), Answer::Accept, "its bond is being replaced");
        for m in [LEGACY, 2, 4, PASSKEY] {
            assert_eq!(answer(m, Some(true), true, false), Answer::Refuse, "{m}");
        }
    }

    #[test]
    fn a_hold_refuses_outside_setup() {
        assert_eq!(answer(NUMERIC_COMPARISON, Some(true), false, true), Answer::Refuse);
        assert_eq!(answer(NUMERIC_COMPARISON, Some(true), true, true), Answer::Accept);
    }

    #[test]
    fn a_pairing_flow_lasts_until_the_bond_settled() {
        assert!(in_flow_at(true, None));
        assert!(in_flow_at(false, Some(Duration::from_secs(5))));
        assert!(!in_flow_at(false, Some(FLOW_SETTLE)));
        assert!(!in_flow_at(false, None));
    }

    #[test]
    fn a_new_pairing_with_the_keys_held_is_stale_evidence() {
        assert!(stale_evidence(NUMERIC_COMPARISON, false, Some(true), Some(true)));
        assert!(!stale_evidence(NUMERIC_COMPARISON, true, Some(true), Some(true)));
        // the classic half was never paired
        assert!(!stale_evidence(NUMERIC_COMPARISON, false, Some(false), Some(true)));
        assert!(!stale_evidence(NUMERIC_COMPARISON, false, Some(true), None));
        assert!(!stale_evidence(PASSKEY, false, Some(true), Some(true)));
    }
}
