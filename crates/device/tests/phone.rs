//! The whole crate against a simulated phone.

mod mock;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use device::{Attached, Event, Over, Pairing, Wifi};
use mock::UDID;
use phone::Device;
use proto::Code;

/// A folder of its own for each test, gone afterwards.
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-device-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn code<T>(r: proto::Result<T>) -> Code {
    r.err().expect("an error").code
}

#[test]
fn facts_battery_storage_over_one_session() {
    let m = mock::phone();
    assert_eq!(m.mux().phones().unwrap(), [Attached { udid: UDID.into(), id: 3, over: Over::Cable }]);
    let p = m.mux().phone(UDID);
    let f = p.facts().unwrap();
    assert_eq!((&*f.name, &*f.model, &*f.ios, &*f.udid), ("Test phone", "iPhone 14 Plus", "26.4.2", UDID));
    assert_eq!((f.language.as_deref(), f.locked, f.time.as_deref()), (Some("en-GB"), Some(false), Some("2023-11-15T00:13:20+02:00")));
    let b = p.battery().unwrap();
    assert_eq!((b.percent, b.charging), (81, true));
    assert_eq!(p.storage().unwrap().free, 5_000_000_000);
    assert_eq!(p.orientation().unwrap(), 3);
    assert_eq!(p.app_icon("com.x.a").unwrap(), b"\x89PNG");
    assert_eq!(m.sessions.load(SeqCst), 1);
}

#[test]
fn what_the_phone_thinks_of_this_pc() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let s = p.host_state().unwrap();
    // the mock doesn't know the second value at all
    assert_eq!((s.attached, s.trusted, s.untrusted_host), (Some(true), None, false));
    *m.untrusted.lock().unwrap() = "SOME-PC".into();
    let s = p.host_state().unwrap();
    assert!(s.untrusted_host && !format!("{s:?}").contains("SOME-PC"));
    assert_eq!(m.sessions.load(SeqCst), 1);
}

#[test]
fn how_it_is_turned_is_asked_on_one_connection() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    assert_eq!(p.orientation().unwrap(), 3);
    // no service can be opened any more
    *m.refuse.lock().unwrap() = Some("InvalidService");
    for _ in 0..5 {
        assert_eq!(p.orientation().unwrap(), 3);
    }
    *m.refuse.lock().unwrap() = None;
    m.drop_all();
    assert_eq!(p.orientation().unwrap(), 3);
}

#[test]
fn a_drop_is_not_noticed() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    p.battery().unwrap();
    m.drop_all();
    // the phone's side may still answer on the old connection for a moment
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while m.sessions.load(SeqCst) < 2 && std::time::Instant::now() < end {
        p.battery().unwrap();
    }
    assert_eq!(m.sessions.load(SeqCst), 2);
    // gone, and back a little later
    m.attached.store(false, SeqCst);
    m.drop_all();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            m.attached.store(true, SeqCst);
        });
        assert_eq!(p.apps(false).unwrap().len(), 2);
    });
}

#[test]
fn calls_in_parallel() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                p.battery().unwrap();
                assert_eq!(p.ls(None, "/DCIM").unwrap().len(), 2);
                assert_eq!(p.apps(true).unwrap().len(), 3);
            });
        }
    });
}

#[test]
fn apps() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let v = p.apps(false).unwrap();
    assert_eq!(v.iter().map(|a| &*a.bundle_id).collect::<Vec<_>>(), ["com.x.a", "com.x.b"]);
    assert!(v[0].file_sharing && !v[0].system && v[0].version == "1.2");
    assert_eq!(p.apps(true).unwrap().iter().filter(|a| a.system).count(), 1);

    let d = Dir::new();
    let ipa = d.0.join("a.ipa");
    std::fs::write(&ipa, b"PK\x03\x04rest").unwrap();
    let seen = Mutex::new(vec![]);
    p.install(&ipa, &|n| seen.lock().unwrap().push(n), &|| false).unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.is_sorted() && seen.last() == Some(&100) && seen.contains(&75), "{seen:?}");
    assert!(!m.files.lock().unwrap().keys().any(|k| k.ends_with(".ipa")));
    std::fs::write(&ipa, b"text").unwrap();
    assert_eq!(code(p.install(&ipa, &|_| (), &|| false)), Code::BadRequest);

    p.uninstall("com.x.a").unwrap();
    assert_eq!(code(p.uninstall("com.x.none")), Code::BadRequest);
    let asked = m.asked.lock().unwrap();
    assert_eq!(asked.iter().filter(|a| a.starts_with("Install PublicStaging/")).count(), 1);
    assert_eq!(asked.iter().filter(|a| a.starts_with("Uninstall")).collect::<Vec<_>>(), ["Uninstall com.x.a"]);
}

#[test]
fn files() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let d = Dir::new();

    let v = p.ls(None, "DCIM").unwrap();
    assert_eq!((&*v[0].name, v[0].dir, v[0].size, v[0].modified.as_deref()), ("a.jpg", false, 3 << 20, Some("2023-11-14T22:13:20Z")));
    // everything drops in the middle of the copy
    m.blocks.store(2, SeqCst);
    assert_eq!(p.pull(None, "/DCIM/a.jpg", &d.0).unwrap(), 3 << 20);
    assert_eq!(std::fs::read(d.0.join("a.jpg")).unwrap(), vec![7; 3 << 20]);
    assert!(m.blocks.load(SeqCst) < 0);
    assert_eq!(p.pull(None, "/DCIM/empty", &d.0).unwrap(), 0);

    // nothing on this PC is replaced, and nothing is left behind
    let kept = d.0.join("kept");
    std::fs::write(&kept, "mine").unwrap();
    assert_eq!(code(p.pull(None, "/DCIM/a.jpg", &kept)), Code::BadRequest);
    assert_eq!(std::fs::read(&kept).unwrap(), b"mine");
    let new = d.0.join("new");
    assert_eq!(code(p.pull(None, "/DCIM/none", &new)), Code::BadRequest);
    assert_eq!(code(p.pull(None, "/DCIM", &new)), Code::BadRequest);
    assert!(!new.exists());
    assert_eq!(code(p.pull(None, "/DCIM/a.jpg", "a.jpg".as_ref())), Code::BadRequest);

    let from = d.0.join("up.bin");
    let body: Vec<u8> = (0..700_000u32).map(|i| i as u8).collect();
    std::fs::write(&from, &body).unwrap();
    m.blocks.store(1, SeqCst);
    // stopped in the middle: no half file under its name
    let asked = std::cell::Cell::new(0);
    let r = p.push(None, &from, "/DCIM/half.bin", &|| asked.replace(asked.get() + 1) == 2);
    assert_eq!(r.unwrap_err().code, Code::Cancelled);
    assert!(asked.get() == 3 && !m.files.lock().unwrap().contains_key("/DCIM/half.bin"));
    assert_eq!(p.push(None, &from, "/DCIM", &|| false).unwrap(), 700_000);
    assert_eq!(m.files.lock().unwrap()["/DCIM/up.bin"].as_ref().unwrap(), &body);
    assert_eq!(code(p.push(None, &from, "/DCIM/up.bin", &|| false)), Code::BadRequest);

    p.delete(None, "/DCIM/up.bin").unwrap();
    assert_eq!(code(p.delete(None, "/DCIM/up.bin")), Code::BadRequest);
    for bad in ["/", "", "../x", "/DCIM/../x"] {
        assert_eq!(code(p.delete(None, bad)), Code::BadRequest);
    }
    assert_eq!(code(p.ls(None, "/DCIM/../..")), Code::BadRequest);
    assert_eq!(code(p.ls(None, "/DCIM/a.jpg")), Code::BadRequest);
}

#[test]
fn shared_documents() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    assert_eq!(p.ls(Some("com.x.shares"), "").unwrap()[0].name, "n.txt");
    assert_eq!(p.pull(Some("com.x.shares"), "n.txt", &d.0).unwrap(), 4);
    let e = p.ls(Some("com.x.other"), "/").err().unwrap();
    assert_eq!(e.code, Code::BadRequest);
    assert_eq!(code(p.delete(Some("com.x.shares"), "Documents")), Code::BadRequest);
}

#[test]
fn crash_reports() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    let mut v: Vec<_> = p.crashes().unwrap().into_iter().map(|f| f.name).filter(|n| n.ends_with(".ips")).collect();
    v.sort();
    assert_eq!(v, ["Retired/y.ips", "x.ips"]);
    assert_eq!(p.crash_pull("Retired/y.ips", &d.0).unwrap(), 3);
    assert_eq!(std::fs::read(d.0.join("y.ips")).unwrap(), b"old");
}

#[test]
fn system_log_goes_on_after_a_drop() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let (n, t) = (Cell::new(0), Instant::now());
    let mut dropped = false;
    p.syslog(
        Some("springboard"),
        Some("LINE"),
        &mut |l| {
            assert!(l.contains("SpringBoard(X)[58]") && !l.contains('\0'));
            n.set(n.get() + 1);
            if n.get() == 20 && !dropped {
                dropped = true;
                m.drop_all();
            }
        },
        &|| n.get() >= 60 || t.elapsed() > Duration::from_secs(20),
    )
    .unwrap();
    assert!(n.get() >= 60);
    let t = Instant::now();
    p.syslog(Some("nobody"), None, &mut |_| panic!(), &|| t.elapsed() > Duration::from_millis(300)).unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[test]
fn packets_to_a_file() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    let to = d.0.join("x.pcap");
    let t = Instant::now();
    let n = p.packets(&to, &|| t.elapsed() > Duration::from_millis(600)).unwrap();
    let b = std::fs::read(&to).unwrap();
    assert!(n > 0);
    assert_eq!(b[..8], [0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0]);
    assert_eq!(b.len() as u64, 24 + n * (16 + 20));
    assert_eq!(code(p.packets(&to, &|| true)), Code::BadRequest);
}

#[test]
fn power_and_notifications() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    p.reboot().unwrap();
    p.shut_down().unwrap();
    // it dropped before the answer: said, and not asked twice
    let e = p.sleep().unwrap_err();
    assert_eq!((e.code, e.retryable), (Code::DeviceError, false));
    p.post("com.x.note").unwrap();
    let got = Cell::new(0);
    p.observe(&["com.x.a", "com.x.b"], &mut |_| got.set(got.get() + 1), &|| got.get() == 2).unwrap();
    let asked = m.asked.lock().unwrap();
    for once in ["Restart", "Sleep", "PostNotification com.x.note"] {
        assert_eq!(asked.iter().filter(|a| *a == once).count(), 1, "{once}");
    }
}

#[test]
fn errors() {
    let m = mock::phone();
    let p = m.mux().grace(Duration::from_millis(300)).phone(UDID);
    for (e, c) in [("PasswordProtected", Code::PhoneLocked), ("InvalidService", Code::DeviceError), ("Odd", Code::DeviceError)] {
        *m.refuse.lock().unwrap() = Some(e);
        assert_eq!(code(p.apps(false)), c, "{e}");
    }
    m.attached.store(false, SeqCst);
    m.drop_all();
    let e = p.battery().unwrap_err();
    assert_eq!((e.code, e.retryable), (Code::NoPhone, true));
    m.attached.store(true, SeqCst);
    p.battery().unwrap();

    m.trusts.lock().unwrap().clear();
    m.drop_all();
    let e = p.battery().unwrap_err();
    assert!(e.code == Code::NotTrusted && e.user_action.is_some());
    assert!(!p.trusted().unwrap());
    assert_eq!(p.basics().unwrap().model, "iPhone 14 Plus");

    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let p = device::Mux::new(nobody, m.records.clone()).grace(Duration::ZERO).phone(UDID);
    assert_eq!(code(p.battery()), Code::PhoneNotReady);
}

#[test]
fn a_silent_phone_times_out() {
    let m = mock::phone();
    m.hang.store(true, SeqCst);
    let t = Instant::now();
    let e = m.mux().phone(UDID).battery().unwrap_err();
    assert_eq!((e.code, e.retryable), (Code::DeviceError, true));
    assert!(t.elapsed() < Duration::from_secs(20));
}

#[test]
fn junk_from_lockdown_is_an_error() {
    let m = mock::phone();
    let p = m.mux().grace(Duration::ZERO).phone(UDID);
    let mut x = 9u64;
    let mut byte = || {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as u8
    };
    for i in 0..60usize {
        let body: Vec<u8> = (0..i * 3).map(|_| byte()).collect();
        let mut b = match i % 3 {
            // claims to be complete, claims too much, says anything
            0 => (body.len() as u32).to_be_bytes().to_vec(),
            1 => vec![0xff; 4],
            _ => vec![],
        };
        if i % 6 == 0 {
            b = vec![0, 0, 0, 8 + body.len() as u8];
            b.extend_from_slice(b"bplist00");
        }
        b.extend(body);
        *m.junk.lock().unwrap() = Some(b);
        let c = code(p.battery());
        assert!(matches!(c, Code::DeviceError), "{c:?}");
    }
}

#[test]
fn watching() {
    let m = mock::phone();
    let (tx, rx) = std::sync::mpsc::channel();
    let w = m.mux().watch(move |e| tx.send(e).unwrap());
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let a = |id| Attached { udid: UDID.into(), id, over: Over::Cable };
    assert_eq!(next(), Event::Attached(a(3)));
    m.attached.store(false, SeqCst);
    assert_eq!(next(), Event::Detached(a(3)));
    m.drop_all();
    m.attached.store(true, SeqCst);
    assert_eq!(next(), Event::Attached(a(4)));
    m.drop_all();
    assert_eq!(next(), Event::Detached(a(4)));
    assert_eq!(next(), Event::Attached(a(5)));
    drop(w);
    // the callback goes away with it
    assert!(rx.recv_timeout(Duration::from_secs(5)).is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Disconnected));
}

/// Wi-Fi that finds only the simulated phone.
fn wifi(m: &std::sync::Arc<mock::Phone>) -> Wifi {
    let air = m.air;
    // what sits at the first address is nothing
    Wifi::at(move || vec!["127.0.0.1:1".parse().unwrap(), air])
}

#[test]
fn over_wifi_when_the_cable_is_out() {
    let m = mock::phone();
    let w = wifi(&m);
    let p = m.mux().wifi(w.clone()).phone(UDID);
    p.battery().unwrap();
    assert!(!p.wifi_allowed().unwrap());
    p.allow_wifi(true).unwrap();
    assert!(p.wifi_allowed().unwrap());
    w.turn(true);
    assert_eq!(p.over().unwrap(), Over::Cable);
    p.apps(false).unwrap();
    assert_eq!(m.air_sessions.load(SeqCst), 0, "the cable goes first");

    m.unplug();
    assert_eq!(p.battery().unwrap().percent, 81);
    assert_eq!(p.over().unwrap(), Over::Wifi);
    assert_eq!(p.facts().unwrap().udid, UDID);
    assert_eq!(p.facts().unwrap().locked, Some(false));
    m.screen.lock().unwrap().locked = true;
    assert_eq!(p.facts().unwrap().locked, Some(true), "asked again, over Wi-Fi");
    m.screen.lock().unwrap().locked = false;
    assert_eq!(p.basics().unwrap().name, "Test phone");
    assert_eq!(m.mux().wifi(w.clone()).phones().unwrap(), [Attached { udid: UDID.into(), id: 0, over: Over::Wifi }]);
    let d = Dir::new();
    assert_eq!(p.pull(None, "/DCIM/a.jpg", &d.0).unwrap(), 3 << 20);
    assert_eq!(p.pull(Some("com.x.shares"), "n.txt", &d.0).unwrap(), 4);
    assert_eq!(p.apps(false).unwrap().len(), 2);
    p.reboot().unwrap();
    let n = Cell::new(0);
    p.syslog(None, None, &mut |_| n.set(n.get() + 1), &|| n.get() > 10).unwrap();
    // another Phone for the same iPhone shares the link
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| m.mux().wifi(w.clone()).phone(UDID).orientation().unwrap());
        }
    });
    assert_eq!(m.hearts.load(SeqCst), 1);
    assert_eq!(code(p.allow_wifi(false)), Code::NoPhone);

    let e = p.packets(&d.0.join("x.pcap"), &|| false).unwrap_err();
    assert!(e.detail.contains("Wi-Fi") && !e.retryable && e.user_action.is_some(), "{e:?}");
    assert!(!d.0.join("x.pcap").exists());

    m.attached.store(true, SeqCst);
    let (sessions, t) = (m.sessions.load(SeqCst), Instant::now());
    while p.over().unwrap() != Over::Cable {
        assert!(t.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
    p.battery().unwrap();
    assert_eq!(m.sessions.load(SeqCst), sessions + 1);
}

#[test]
fn a_log_and_a_copy_move_between_cable_and_wifi() {
    let m = mock::phone();
    let w = wifi(&m);
    w.turn(true);
    m.wifi.store(true, SeqCst);
    let p = m.mux().wifi(w).phone(UDID);
    let (n, t) = (Cell::new(0), Instant::now());
    p.syslog(
        None,
        None,
        &mut |_| {
            n.set(n.get() + 1);
            match n.get() {
                20 => m.unplug(),
                // to the cable again, as the Wi-Fi goes
                60 => {
                    m.attached.store(true, SeqCst);
                    m.leave();
                }
                _ => {}
            }
        },
        &|| n.get() >= 100 || t.elapsed() > Duration::from_secs(20),
    )
    .unwrap();
    assert!(n.get() >= 100 && m.air_sessions.load(SeqCst) > 0);

    m.wifi.store(true, SeqCst);
    m.attached.store(false, SeqCst);
    m.blocks.store(1, SeqCst);
    let d = Dir::new();
    // the cable is cut after the first block
    m.attached.store(true, SeqCst);
    std::thread::scope(|s| {
        s.spawn(|| {
            while m.blocks.load(SeqCst) >= 0 {
                std::thread::yield_now();
            }
            m.attached.store(false, SeqCst);
        });
        assert_eq!(p.pull(None, "/DCIM/a.jpg", &d.0).unwrap(), 3 << 20);
    });
}

#[test]
fn wifi_stays_off_and_fails_plainly() {
    let m = mock::phone();
    m.wifi.store(true, SeqCst);
    m.unplug();
    let w = wifi(&m);
    let mux = m.mux().grace(Duration::from_millis(300)).wifi(w.clone());
    let p = mux.phone(UDID);
    assert_eq!(code(p.battery()), Code::NoPhone);
    assert_eq!(m.air_sessions.load(SeqCst), 0);
    assert!(mux.phones().unwrap().is_empty());

    w.turn(true);
    p.battery().unwrap();
    w.turn(false);
    assert_eq!(code(p.battery()), Code::NoPhone);

    w.turn(true);
    m.leave();
    let e = p.battery().unwrap_err();
    assert!(e.code == Code::NoPhone && e.retryable && e.detail.contains("Wi-Fi") && e.user_action.is_some(), "{e:?}");
    // another phone of the same PC
    m.wifi.store(true, SeqCst);
    assert_eq!(code(mux.phone("00008110-0000000000000099").battery()), Code::NoPhone);
    m.trusts.lock().unwrap().clear();
    assert_eq!(code(p.battery()), Code::NotTrusted);
    assert_eq!(code(p.pair(Duration::from_secs(1))), Code::NoPhone);
}

#[test]
fn watching_the_wifi() {
    let m = mock::phone();
    m.wifi.store(true, SeqCst);
    m.unplug();
    let w = wifi(&m);
    let (tx, rx) = std::sync::mpsc::channel();
    let _w = m.mux().wifi(w.clone()).watch(move |e| tx.send(e).unwrap());
    assert!(rx.recv_timeout(Duration::from_millis(700)).is_err());
    let a = Attached { udid: UDID.into(), id: 0, over: Over::Wifi };
    w.turn(true);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Attached(a.clone()));
    w.turn(false);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Event::Detached(a));
    assert_eq!(m.hearts.load(SeqCst), 0, "looking needs no heartbeat");
}

/// Whoever sits at the phone's address may say anything before the login.
#[test]
fn junk_from_the_network_is_an_error() {
    use std::io::{Read, Write};
    let m = mock::phone();
    m.unplug();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut x = 5u64;
        let mut next = || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as usize
        };
        for (i, s) in l.incoming().enumerate() {
            let mut s = s.unwrap();
            let mut n = [0; 4];
            if s.read_exact(&mut n).is_err() || s.read_exact(&mut vec![0; u32::from_be_bytes(n) as usize]).is_err() {
                continue;
            }
            let mut b: Vec<u8> = match i % 4 {
                0 => vec![],
                1 => b"bplist00".to_vec(),
                2 => b"<plist><dict>".repeat(300),
                _ => b"<plist><dict><key>EnableSessionSSL</key><true/></dict></plist>".to_vec(),
            };
            if i % 4 != 3 {
                b.extend((0..next() % 200).map(|_| next() as u8));
            }
            let claim = if i % 7 == 6 { u32::MAX } else { b.len() as u32 };
            let _ = s.write_all(&claim.to_be_bytes());
            let _ = s.write_all(&b);
            // and then junk instead of TLS
            let _ = s.write_all(&(0..next() % 100).map(|_| next() as u8).collect::<Vec<u8>>());
        }
    });
    let w = Wifi::at(move || vec![at]);
    w.turn(true);
    let p = m.mux().grace(Duration::ZERO).wifi(w).phone(UDID);
    for _ in 0..80 {
        let c = code(p.battery());
        assert!(matches!(c, Code::NoPhone | Code::NotTrusted | Code::DeviceError), "{c:?}");
    }
}

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());
struct Log;
impl std::io::Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn pairing_and_no_word_of_it_in_the_log() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(|| Log).init();
    let m = mock::phone();
    m.records.0.lock().unwrap().clear();
    let p = m.mux().phone(UDID);
    assert_eq!(code(p.facts()), Code::NotTrusted);

    // enough time for an unoptimised RSA key
    let long = Duration::from_secs(90);
    m.pair.lock().unwrap().push_back("UserDeniedPairing");
    assert_eq!(p.pair(long).unwrap(), Pairing::Denied);

    p.ask_again();
    // unanswered: the same question stays open between calls
    assert_eq!(p.pair(Duration::from_millis(1)).unwrap(), Pairing::Pending);
    m.pair.lock().unwrap().push_back("");
    assert_eq!(p.pair(long).unwrap(), Pairing::Paired);
    let asked = m.asked.lock().unwrap().clone();
    assert_eq!(asked.last(), asked.get(1));
    assert_ne!(asked.first(), asked.last());

    assert_eq!(p.facts().unwrap().ios, "26.4.2");
    assert_eq!(m.mux().phone(UDID).pair(Duration::ZERO).unwrap(), Pairing::Paired);
    assert_eq!(m.asked.lock().unwrap().len(), asked.len());

    m.unplug();
    m.wifi.store(true, SeqCst);
    let w = wifi(&m);
    w.turn(true);
    let q = m.mux().wifi(w).phone(UDID);
    // the mock's TLS key is not the one of this new record
    assert_eq!(code(q.facts()), Code::NotTrusted);
    m.attached.store(true, SeqCst);

    assert!(p.forget());
    assert!(!p.trusted().unwrap());

    tracing::info!("the log works");
    let log = String::from_utf8_lossy(&LOG.lock().unwrap()).into_owned();
    assert!(log.contains("the log works"));
    for secret in ["PRIVATE KEY", "HostPrivateKey", "RootPrivateKey", "HostID", "EscrowBag"] {
        assert!(!log.contains(secret), "{secret} was logged");
    }
}

#[test]
fn a_locked_phone_can_not_be_asked_yet() {
    let m = mock::phone();
    m.records.0.lock().unwrap().clear();
    let p = m.mux().phone(UDID);
    m.pair.lock().unwrap().extend(["PasswordProtected"; 50]);
    let end = Instant::now() + Duration::from_secs(90);
    while p.pair(Duration::from_millis(200)).unwrap() != Pairing::Locked {
        assert!(Instant::now() < end);
    }
}
