//! Milestone 0 hardware checks. `m0 env` is read-only; `m0 driver ...` asks for admin; `m0 session`
//! holds the phone and takes commands on stdin (see `session::HELP`).

mod halt;
mod hid;
mod screen;
mod services;
mod session;
mod vision;

use std::sync::OnceLock;
use std::time::Instant;

use setup::{apple, driver};
use winbase::elevate;
use winbase::setup::{pnp, Log, Opts, Outcome};

pub fn t0() -> Instant {
    static T: OnceLock<Instant> = OnceLock::new();
    *T.get_or_init(Instant::now)
}

/// One stamped line on stdout.
#[macro_export]
macro_rules! say {
    ($($a:tt)*) => {{
        use std::io::Write;
        // the text first: an argument may block, or print from another thread
        let text = format!($($a)*);
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "[{:8.3}] {text}", $crate::t0().elapsed().as_secs_f64());
        let _ = o.flush();
    }};
}

pub fn out_dir() -> std::path::PathBuf {
    let d = std::path::PathBuf::from("m0-out");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn main() {
    t0();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match a.as_slice() {
        ["env"] => env(),
        ["driver", verb @ ("bind" | "release" | "restore"), rest @ ..] => driver_step(verb, rest),
        ["trust"] => {
            match services::Muxd::start() {
                Some(_mux) => services::trust(),
                None => 1,
            }
        }
        ["replay", file] => screen::replay(file),
        ["forget", id] => forget(id),
        ["session", rest @ ..] => session::run(rest),
        _ => {
            println!(
                "m0 env                              what this PC and phone look like (read-only)\n\
                 m0 driver bind|release|restore      phone to libusb0 | back to Apple | full undo (admin prompt)\n\
                 m0 trust                            check 0.2: pair with lockdown over csmuxd\n\
                 m0 replay FILE.vrec                 decode a recorded session, no phone\n\
                 m0 forget DEVICE-ID                 remove one phone's Bluetooth LE bond from this PC\n\
                 m0 session [--map abs|abs-rel|rel] [--no-capture] [--no-bt] [--client DEVICE-ID]\n\n{}",
                session::HELP
            );
            2
        }
    };
    std::process::exit(code);
}

pub const PHONE_IN_USE: &str = "another program on this PC is serving the phone: close it first";

/// Something else already runs a usbmux server on our port, so it holds the phone.
pub fn phone_in_use() -> bool {
    std::net::TcpListener::bind(("127.0.0.1", usb::csmuxd::PORT)).is_err()
}

/// The one iPhone on USB, or why there is not exactly one.
fn one_phone() -> Result<pnp::Device, String> {
    let mut v: Vec<pnp::Device> =
        pnp::devices(Some("USB"), true)?.into_iter().filter(|d| driver::is_apple_parent(&d.instance_id).is_some()).collect();
    match v.len() {
        0 => Err("no iPhone on USB".into()),
        1 => Ok(v.remove(0)),
        n => Err(format!("{n} iPhones on USB: leave only the test phone plugged in")),
    }
}

fn env() -> i32 {
    match bt::hid::ble::on_winrt(bt::hid::ble::get_adapter_info) {
        Ok(a) => say!(
            "bluetooth: {} on={} LE={} peripheral={} central={}",
            a.name, a.powered_on, a.low_energy_supported, a.peripheral_supported, a.central_supported
        ),
        Err(e) => say!("bluetooth: {e}"),
    }
    match bt::hid::ble::on_winrt(bt::hid::ble::targets::list_targets) {
        Ok(v) => v.iter().for_each(|t| say!("LE bond: {:?} connected={} id={}", t.name, t.connected, t.id)),
        Err(e) => say!("LE bonds: {e}"),
    }
    say!("phone held by another program: {}", phone_in_use());
    say!("Apple usbmux running: {}", apple::usbmux_running());
    say!("our driver record: {:?}", driver::state_file());
    match one_phone() {
        Ok(d) => {
            let udid = services::udid_of(&d.instance_id);
            say!("phone: driver={} filters={:?} {}", d.service, d.filters(), pnp_status(&d));
            say!("shared with WSL (usbipd): {}", driver::shared_with_wsl(&d));
            say!("our pair record: {}", usb::lockdown::store::load(&udid).is_some());
            say!("Apple pair record: {}", usb::lockdown::pair_record_path(&udid).exists());
        }
        Err(e) => say!("phone: {e}"),
    }
    0
}

fn pnp_status(d: &pnp::Device) -> String {
    let s = pnp::status(&d.instance_id);
    format!("started={} problem={}", s.started, s.problem)
}

fn driver_step(verb: &str, rest: &[&str]) -> i32 {
    if !elevate::is_elevated() {
        if let Err(e) = preflight(verb) {
            say!("{e}");
            return 2;
        }
        let log = std::env::temp_dir().join(format!("iphone-mcp-driver-{}.log", std::process::id()));
        let args = ["driver", verb, "--log", &log.to_string_lossy()].map(str::to_string);
        say!("driver {verb}: Windows asks for permission now");
        let t = Instant::now();
        let r = elevate::run_self_elevated(&args);
        println!("{}", std::fs::read_to_string(&log).unwrap_or_default());
        let _ = std::fs::remove_file(&log);
        say!("driver {verb}: {} ms, prompt included", t.elapsed().as_millis());
        if verb != "bind" {
            // as the user, not elevated: the app's own process
            match apple::start_store_usbmux() {
                Ok(started) => say!("Apple usbmux {}", if started { "started" } else { "was already running" }),
                Err(e) => say!("Apple usbmux not started: {e}"),
            }
        }
        return match r {
            Ok(0) => 0,
            Ok(elevate::DECLINED) => {
                say!("the prompt was declined");
                3
            }
            Ok(c) => c as i32,
            Err(e) => {
                say!("{e}");
                1
            }
        };
    }
    let log = match rest {
        ["--log", p] => Log::to_file(std::path::Path::new(p)).unwrap_or_default(),
        _ => Log::new(),
    };
    let o = Opts::default();
    let t = Instant::now();
    let r = match verb {
        "bind" => preflight(verb).map_or_else(Outcome::Failed, |()| driver::switch_to_libusb0(&o, &log)),
        "release" => driver::release_to_apple(&o, &log),
        _ => driver::restore_apple_driver(&o, &log),
    };
    log.line(format!("{}: {} ({} ms)", r.word(), r.message(), t.elapsed().as_millis()));
    r.failed() as i32
}

/// Only a bind can hurt something else: another tool may hold the phone.
fn preflight(verb: &str) -> Result<(), String> {
    if verb != "bind" {
        return Ok(());
    }
    if phone_in_use() {
        return Err(PHONE_IN_USE.into());
    }
    let d = one_phone()?;
    if driver::shared_with_wsl(&d) {
        return Err("usbipd shares this phone with WSL: run `usbipd unbind` for it first".into());
    }
    Ok(())
}

/// Removes one LE bond, by exact id, and nothing else.
fn forget(id: &str) -> i32 {
    let id = id.to_string();
    let r = bt::com::on_mta_thread(move || bt::devices::unpair(&windows::core::HSTRING::from(id), false));
    say!("unpair: {r:?}. On the phone: Settings > Bluetooth > (i) next to this PC > Forget This Device");
    matches!(r, Some(Ok(_))) as i32 ^ 1
}
