//! Bind, release and undo, as decisions over a [`Machine`]: Windows in `machine`, a simulated PC
//! in the tests.
//!
//! Hard rule: libusb0 is only ever the phone's function driver. As a filter on Apple's stack it
//! bugchecked Windows twice (WDF_VIOLATION 0x10D).

use proto::{Code, Error};
use winbase::setup::Log;

use crate::package::Package;
use crate::record::{Loaded, State};

/// An iPhone Windows knows, plugged in or remembered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// PnP instance id.
    pub id: String,
    /// `USB\VID_05AC&PID_12A8`
    pub hwid: String,
    pub present: bool,
    pub service: String,
    pub inf: String,
    pub upper: Vec<String>,
    pub lower: Vec<String>,
    /// 0: none.
    pub problem: u32,
}

impl Node {
    fn on_libusb(&self) -> bool {
        self.service.eq_ignore_ascii_case("libusb0")
    }
}

type Done = Result<(), String>;

pub trait Machine {
    fn load(&self) -> Loaded;
    fn save(&self, s: &State) -> Done;
    fn clear(&self) -> Done;

    fn phones(&self) -> Vec<Node>;
    fn package(&self, oem: &str) -> Option<Package>;
    /// Every libusb-win32 package, ours and others'.
    fn libusb_packages(&self) -> Vec<Package>;
    fn apple_packages(&self, hwid: &str) -> Vec<Package>;
    /// Devices other than iPhones, present or not, on this package.
    fn others_on(&self, oem: &str) -> usize;
    /// The same, on the libusb0 service.
    fn others_on_libusb0(&self) -> usize;

    /// Stages the public package; its `oemN.inf`.
    fn stage_base(&self) -> Result<String, String>;
    /// Makes, signs and stages our package for one product; its `oemN.inf` and the thumbprint.
    /// The private key is gone before the certificate is trusted.
    fn stage_ours(&self, hwid: &str) -> Result<(String, String), String>;
    fn unstage(&self, oem: &str) -> Done;
    /// Thumbprints of our certificates still trusted.
    fn certificates(&self) -> Result<Vec<String>, String>;
    fn remove_certificate(&self, thumbprint: &str) -> Done;
    fn delete_key(&self) -> Done;
    fn service_exists(&self) -> bool;
    fn delete_service(&self) -> Done;

    /// Puts a staged package on one phone, whatever Windows ranks higher.
    fn force(&self, phone: &Node, oem: &str) -> Done;
    /// Forgets a phone that isn't plugged in, driver choice included.
    fn forget(&self, id: &str) -> Done;
    fn set_filters(&self, id: &str, upper: &[String], lower: &[String]) -> Done;
    /// Waits, bounded, until the phone runs on libusb0 or on something else.
    fn settle(&self, id: &str, libusb0: bool);
    /// Waits, bounded, until the phone runs at all.
    fn wait_ok(&self, id: &str) -> bool;
    fn rescan(&self) -> Done;
    /// True when Apple's service or process was running.
    fn stop_apple(&self) -> bool;
    fn start_apple(&self);
    fn now(&self) -> String;
}

/// Said whenever a phone can only go back at its next connection.
pub const NEXT_TIME: &str = "This iPhone isn't plugged in. It returns to Apple's driver the next time it is.";
/// The same without Apple's driver on the PC.
pub const NEXT_TIME_PLAIN: &str = "This iPhone isn't plugged in. It gets Windows' own driver the next time it is, as Apple's isn't installed on this PC.";
const NOW_PLAIN: &str = "It is on Windows' own driver, as Apple's isn't installed on this PC.";
const NOT_YET: &str = "This iPhone isn't plugged in. Windows would give it our driver again until the other iPhone is released too.";

fn failed(d: impl Into<String>) -> Error {
    Error::new(Code::UsbSwitchFailed, d)
}

fn phone(m: &dyn Machine, id: &str) -> Option<Node> {
    m.phones().into_iter().find(|n| n.id.eq_ignore_ascii_case(id))
}

fn on_ours(m: &dyn Machine, n: &Node) -> bool {
    n.on_libusb() && m.package(&n.inf).is_some_and(|p| p.is_ours())
}

/// The record, or what can be told without one: our own package and certificate have our names
/// on them. What stays unknown is assumed to have been there before us.
fn record(m: &dyn Machine, log: &Log) -> Option<State> {
    let why = match m.load() {
        Loaded::Found(s) => return Some(s),
        Loaded::Unusable(e) => e,
        Loaded::None => String::new(),
    };
    let ours = m.libusb_packages().into_iter().find(Package::is_ours);
    let certs = m.certificates().unwrap_or_default();
    if ours.is_none() && certs.is_empty() && why.is_empty() {
        return None;
    }
    log.line(format!("no usable undo record ({}): going by what is ours", if why.is_empty() { "there is none" } else { &why }));
    Some(State {
        created: m.now(),
        our_package: ours.map(|p| p.oem),
        cert_thumbprint: certs.into_iter().next(),
        libusb0_service_existed: true,
        // as in an older record: who staged it can't be told
        ms_package_existed: None,
        // Apple's service starts again if it is installed
        amds_stopped: true,
        devices: m.phones().into_iter().filter(|n| on_ours(m, n)).map(|n| n.id).collect(),
        ..State::default()
    })
}

/// Only names Apple's driver puts there may be put back.
fn apples(filters: &[String]) -> Vec<String> {
    filters.iter().filter(|f| f.starts_with("Apple") && f.bytes().all(|b| b.is_ascii_alphanumeric())).cloned().collect()
}

/// Puts Apple's filter back on a phone that kept Apple's driver but lost it to a switch that
/// stopped half way. Installing Apple's package again does this by itself.
fn restore_filters(m: &dyn Machine, s: &State, log: &Log) -> Done {
    let want = apples(&s.filters_removed);
    for n in m.phones().into_iter().filter(|n| lost_filter(m.package(&n.inf), s, n)) {
        m.set_filters(&n.id, &n.upper, &want)?;
        log.line("Apple's filter is back on the phone");
    }
    Ok(())
}

/// A switch of this phone stopped half way: it is on Apple's driver, without the filter it had.
pub(crate) fn lost_filter(on: Option<Package>, s: &State, n: &Node) -> bool {
    let apple = !n.on_libusb() && on.is_some_and(|p| p.is_apple(&n.hwid));
    !apples(&s.filters_removed).is_empty() && apple && n.lower.is_empty() && s.phones().any(|p| p.eq_ignore_ascii_case(&n.id))
}

/// Made by the older code, in a folder every user could add files to, or by nobody knows whom.
/// It works, but is not used again: the next bind makes a new one.
fn older(s: &State) -> bool {
    s.ms_package_existed.is_none()
}

/// A new connection gets Apple's driver although ours is staged. If not, ours must not stay:
/// Windows would put it on this phone again, and on every other iPhone of the model.
fn apple_wins(m: &dyn Machine, hwid: &str) -> bool {
    let ours: Vec<Package> = m.libusb_packages().into_iter().filter(Package::is_ours).collect();
    ours.is_empty() || m.apple_packages(hwid).iter().any(|a| ours.iter().all(|o| a.outranks(o)))
}

/// The end of a release: the phone is off our driver, or forgotten. Removes our package too when
/// it must not stay, and says what is true then.
fn leave(m: &dyn Machine, node: &Node, rec: Option<&State>, log: &Log) -> proto::Result<String> {
    if !apple_wins(m, &node.hwid) || rec.is_some_and(older) {
        if m.phones().iter().any(|n| n.id != node.id && n.present && on_ours(m, n)) {
            // releasing that one comes here again
            return Ok(if node.present { "it is off our driver".into() } else { NOT_YET.into() });
        }
        log.line("our driver package goes too, so that Windows doesn't choose it by itself");
        undo(m, log)?;
    }
    let apple = !m.apple_packages(&node.hwid).is_empty();
    Ok(match (node.present, apple) {
        (true, true) => "it is on Apple's driver".into(),
        (true, false) => NOW_PLAIN.into(),
        (false, true) => NEXT_TIME.into(),
        (false, false) => NEXT_TIME_PLAIN.into(),
    })
}

/// Puts one plugged-in iPhone on our driver.
pub fn bind(m: &dyn Machine, id: &str, holder: &str, log: &Log) -> proto::Result<()> {
    let node = phone(m, id).filter(|n| n.present).ok_or_else(|| Error::new(Code::NoPhone, "that iPhone is not plugged in"))?;
    if node.on_libusb() && !on_ours(m, &node) {
        return Err(Error::new(Code::PhoneInUse, "Another program put its own libusb driver on this iPhone").user("Undo that program's driver change first, then try again."));
    }
    // csmuxd serves one phone: a second one would be switched and then not work
    for other in m.phones().into_iter().filter(|n| n.id != node.id && on_ours(m, n)) {
        if other.present {
            return Err(Error::new(Code::PhoneInUse, "iphone-mcp is using another iPhone, and can only use one at a time")
                .user("Unplug the other iPhone, or switch it to `apple` mode first."));
        }
        m.forget(&other.id).map_err(failed)?;
        log.line("an iPhone that isn't plugged in was taken off our driver");
    }
    let mut rec = record(m, log);
    let have = |s: &State| s.our_package.as_ref().and_then(|o| m.package(o)).filter(|p| p.is_ours() && p.covers(&node.hwid));
    let healthy = on_ours(m, &node) && node.upper.is_empty() && node.lower.is_empty() && node.problem == 0;
    if let Some(s) = &mut rec
        && let Some(p) = have(s)
        && (healthy || !older(s))
    {
        s.holder = Some(holder.into());
        s.device = Some(node.id.clone());
        if !s.devices.contains(&node.id) {
            s.devices.push(node.id.clone());
        }
        m.save(s).map_err(failed)?;
        if healthy {
            return Ok(());
        }
        // a fresh connection may have brought Apple's driver back
        return put(m, s, &node, &p.oem, log).map_err(|e| {
            let back = release(m, &node.id, None, log).err().map(|e| format!("; giving it back failed too: {}", e.detail));
            failed(e + &back.unwrap_or_default())
        });
    }
    if let Some(s) = &rec {
        // another model, an older package, or it is gone; no other phone uses it (checked above)
        log.line("the last switch doesn't fit this iPhone: undoing it first");
        undo_with(m, s, log)?;
    }
    fresh(m, &node, holder, log).map_err(|e| {
        let back = undo(m, log).err().map(|e| format!("; undoing it failed too: {}", e.detail));
        failed(e + &back.unwrap_or_default())
    })
}

fn fresh(m: &dyn Machine, node: &Node, holder: &str, log: &Log) -> Done {
    let there = m.libusb_packages().into_iter().find(Package::is_base);
    let mut s = State {
        created: m.now(),
        hwid: node.hwid.clone(),
        device: Some(node.id.clone()),
        devices: vec![node.id.clone()],
        original_driver: Some(node.inf.clone()),
        libusb0_service_existed: m.service_exists(),
        ms_package_existed: Some(there.is_some()),
        holder: Some(holder.into()),
        ..State::default()
    };
    // written before each change, so one that stops half way can be undone
    m.save(&s)?;
    s.ms_package = Some(match there {
        Some(p) => p.oem,
        None => m.stage_base()?,
    });
    m.save(&s)?;
    // staging changes nothing on the phone: everything that can be refused comes before that
    let (ours, thumbprint) = m.stage_ours(&node.hwid)?;
    log.line(format!("packages: {} and {ours}", s.ms_package.as_deref().unwrap_or_default()));
    s.our_package = Some(ours.clone());
    s.cert_thumbprint = Some(thumbprint);
    m.save(&s)?;
    put(m, &mut s, node, &ours, log)
}

/// Stops Apple's service, takes Apple's filter off, forces our package on and checks the result.
fn put(m: &dyn Machine, s: &mut State, node: &Node, oem: &str, log: &Log) -> Done {
    s.amds_stopped |= m.stop_apple();
    m.save(s)?;
    if !m.wait_ok(&node.id) {
        return Err("the phone did not come back after stopping Apple's service".into());
    }
    // a forced driver change keeps AppleLowerFilter (KMDF); libusb0 must never run on top of it
    let now = phone(m, &node.id).ok_or("the phone is gone")?;
    let filters = [now.upper, now.lower].concat();
    if !filters.is_empty() {
        for f in filters {
            if !s.filters_removed.contains(&f) {
                s.filters_removed.push(f);
            }
        }
        m.save(s)?;
        m.set_filters(&node.id, &[], &[])?;
        if phone(m, &node.id).is_some_and(|n| !n.upper.is_empty() || !n.lower.is_empty()) {
            return Err("the phone's filter drivers could not be removed".into());
        }
    }
    m.force(node, oem)?;
    m.settle(&node.id, true);
    let now = phone(m, &node.id).filter(|n| n.present).ok_or("the phone did not come back")?;
    log.line(format!("the phone is on {} ({}), problem {}", now.service, now.inf, now.problem));
    if !on_ours(m, &now) || now.problem != 0 {
        // 52: signature rejected, 39: load failed
        return Err(format!("Windows did not start our driver on the phone (problem {})", now.problem));
    }
    if !now.upper.is_empty() || !now.lower.is_empty() {
        return Err("a filter driver is back in the phone's stack".into());
    }
    Ok(())
}

/// Gives one iPhone back to Apple's driver. Our package stays staged, so the next bind is one
/// install. `holder`: only when the last bind was made by this helper.
pub fn release(m: &dyn Machine, id: &str, holder: Option<&str>, log: &Log) -> proto::Result<String> {
    let rec = record(m, log);
    if let (Some(h), Some(s)) = (holder, &rec)
        && s.holder.as_deref().is_some_and(|x| x != h)
    {
        return Ok("a newer process uses this iPhone now".into());
    }
    let start_apple = || {
        if rec.as_ref().is_some_and(|s| s.amds_stopped) {
            m.start_apple();
        }
    };
    let Some(node) = phone(m, id) else { return Ok("Windows doesn't know this iPhone".into()) };
    if !node.on_libusb() {
        if let Some(s) = &rec {
            restore_filters(m, s, log).map_err(failed)?;
        }
        start_apple();
        return leave(m, &node, rec.as_ref(), log);
    }
    if !on_ours(m, &node) {
        return Err(Error::new(Code::PhoneInUse, "Another program put its own libusb driver on this iPhone, so it stays as it is"));
    }
    if !node.present {
        // Windows keeps the driver of a phone it knows: forgotten, it is new at its next plug-in
        m.forget(&node.id).map_err(failed)?;
        if phone(m, id).is_some_and(|n| n.on_libusb()) {
            return Err(failed("Windows kept our driver for this iPhone, which isn't plugged in").user("Plug the iPhone in, then try again."));
        }
        start_apple();
        return leave(m, &node, rec.as_ref(), log);
    }
    // the one it had, if that number still is Apple's; else the newest that is
    let recorded = rec.as_ref().and_then(|s| s.original_driver.as_ref()).and_then(|o| m.package(o)).filter(|p| p.is_apple(&node.hwid));
    let apple = recorded.or_else(|| m.apple_packages(&node.hwid).into_iter().max_by(|a, b| a.staged.cmp(&b.staged)));
    if let Some(p) = apple {
        match m.force(&node, &p.oem) {
            Ok(()) => {
                m.settle(id, false);
                if phone(m, id).is_some_and(|n| n.present && !n.on_libusb() && n.problem == 0) {
                    start_apple();
                    return leave(m, &node, rec.as_ref(), log);
                }
                log.line("the phone did not start on Apple's driver");
            }
            Err(e) => log.line(format!("putting Apple's driver back: {e}")),
        }
    }
    if m.phones().iter().any(|n| n.id != node.id && n.present && on_ours(m, n)) {
        return Err(failed("Apple's driver could not be put back, and removing ours would stop the other iPhone").user("Unplug the other iPhone, then try again."));
    }
    log.line("removing our driver instead");
    undo(m, log)?;
    leave(m, &node, None, log)
}

/// Undoes everything, best effort: every step runs. The record goes only when nothing is left;
/// otherwise it stays, so that the next try can finish.
pub fn undo(m: &dyn Machine, log: &Log) -> proto::Result<String> {
    match record(m, log) {
        Some(s) => undo_with(m, &s, log),
        None => Ok("There was nothing to undo.".into()),
    }
}

fn undo_with(m: &dyn Machine, s: &State, log: &Log) -> proto::Result<String> {
    let mut bad: Vec<String> = Vec::new();
    let mut absent = None;
    let mut check = |what: &str, r: Done| {
        if let Err(e) = r {
            log.line(format!("{what}: {e}"));
            bad.push(format!("{what}: {e}"));
        }
    };
    let ours: Vec<Package> = m.libusb_packages().into_iter().filter(Package::is_ours).collect();
    for n in m.phones().iter().filter(|n| !n.present && on_ours(m, n)) {
        absent = Some(n.hwid.clone());
        check("an iPhone that isn't plugged in", m.forget(&n.id));
    }
    for p in &ours {
        check(&p.oem, m.unstage(&p.oem));
    }
    // the public package: ours to remove only if it wasn't there before and nobody uses it
    let base = m.libusb_packages().into_iter().filter(Package::is_base).find(|p| s.ms_package.as_ref().is_none_or(|o| o.eq_ignore_ascii_case(&p.oem)));
    if let Some(p) = base {
        let before = s.ms_package_existed.unwrap_or(p.staged < s.created);
        match m.others_on(&p.oem) {
            _ if before => log.line(format!("{} may be another program's: it stays", p.oem)),
            0 => check(&p.oem, m.unstage(&p.oem)),
            n => log.line(format!("{n} other devices use {}: it stays", p.oem)),
        }
    }
    match m.certificates() {
        Ok(v) => v.iter().for_each(|t| check("the certificate", m.remove_certificate(t))),
        Err(e) => check("the certificate", Err(e)),
    }
    check("the signing key", m.delete_key());
    let shared = m.others_on_libusb0() > 0 || m.libusb_packages().iter().any(|p| !p.is_ours());
    if !s.libusb0_service_existed && !shared && m.service_exists() {
        check("the libusb0 service", m.delete_service());
    }
    check("the rescan", m.rescan());
    let was: Vec<Node> = m.phones().into_iter().filter(|n| n.present && s.phones().any(|p| p.eq_ignore_ascii_case(&n.id))).collect();
    for n in was {
        m.settle(&n.id, false);
        let still = phone(m, &n.id).is_some_and(|n| n.on_libusb() && (n.inf.is_empty() || ours.iter().any(|p| p.oem.eq_ignore_ascii_case(&n.inf))));
        check("the phone", if still { Err("it is still on our driver; close programs that use it, or unplug it".into()) } else { Ok(()) });
    }
    check("Apple's filter", restore_filters(m, s, log));
    if s.amds_stopped {
        m.start_apple();
    }
    // what counts is what is there now, not what the calls said
    if m.libusb_packages().iter().any(Package::is_ours) {
        check("our driver package", Err("it is still installed".into()));
    }
    if m.certificates().is_ok_and(|c| !c.is_empty()) {
        check("our certificate", Err("it is still trusted".into()));
    }
    if !bad.is_empty() {
        return Err(failed(format!("Not everything could be undone; what is left is remembered. {}", bad.join("; "))));
    }
    m.clear().map_err(failed)?;
    Ok(match absent {
        None => "Everything was undone.".into(),
        Some(h) if m.apple_packages(&h).is_empty() => NEXT_TIME_PLAIN.into(),
        Some(_) => NEXT_TIME.into(),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::package::tests::{apple, base, ours};
    use crate::record::tests::OLD;

    const HW: &str = r"USB\VID_05AC&PID_12A8";
    const A: &str = r"USB\VID_05AC&PID_12A8\000081100000000000000002";
    const B: &str = r"USB\VID_05AC&PID_12A8\B";

    #[derive(Clone)]
    #[allow(clippy::large_enum_variant)] // one per simulated PC
    enum Rec {
        Good(State),
        Torn,
    }

    #[derive(Default)]
    struct Pc {
        rec: Option<Rec>,
        phones: Vec<Node>,
        packages: Vec<Package>,
        certs: Vec<String>,
        key: bool,
        service: bool,
        apple_runs: bool,
        /// Packages of other programs' devices that run on libusb0.
        others: Vec<String>,
        /// Calls that fail.
        fail: Vec<&'static str>,
        did: Vec<String>,
        next: u32,
    }

    struct Sim(RefCell<Pc>);

    fn node(id: &str, present: bool) -> Node {
        Node { id: id.into(), hwid: HW.into(), present, service: "usbccgp".into(), inf: "oem648.inf".into(), lower: vec!["AppleLowerFilter".into()], ..Node::default() }
    }

    /// The phone on a PC without Apple's driver.
    fn plain(id: &str) -> Node {
        Node { inf: "wpdmtp.inf".into(), service: "WUDFWpdMtp".into(), lower: vec![], ..node(id, true) }
    }

    impl Sim {
        fn new() -> Sim {
            Sim(RefCell::new(Pc { phones: vec![node(A, true)], packages: vec![apple("oem648.inf")], apple_runs: true, next: 900, ..Pc::default() }))
        }
        /// A PC as the older code left it.
        fn old() -> Sim {
            let s = Sim::new();
            s.pc(|p| {
                p.rec = Some(Rec::Good(serde_json::from_str(OLD).unwrap()));
                p.packages.extend([base("oem777.inf"), ours("oem843.inf")]);
                p.certs = vec!["AB".into()];
                (p.service, p.apple_runs) = (true, false);
                let n = &mut p.phones[0];
                (n.service, n.inf, n.lower) = ("libusb0".into(), "oem843.inf".into(), vec![]);
            });
            s
        }
        fn pc<T>(&self, f: impl FnOnce(&mut Pc) -> T) -> T {
            f(&mut self.0.borrow_mut())
        }
        fn step(&self, name: &'static str, what: &str) -> Done {
            self.pc(|p| {
                p.did.push(format!("{name} {what}").trim().into());
                if p.fail.contains(&name) { Err(format!("{name} refused")) } else { Ok(()) }
            })
        }
        fn state(&self) -> State {
            self.pc(|p| match &p.rec {
                Some(Rec::Good(s)) => s.clone(),
                _ => panic!("no record"),
            })
        }
        fn a(&self) -> Node {
            phone(self, A).unwrap()
        }
        fn clean(&self) {
            self.pc(|p| {
                assert!(p.rec.is_none() && p.certs.is_empty() && !p.key, "{:?}", p.did);
                assert!(!p.packages.iter().any(Package::is_ours));
            });
        }
        fn stage(&self, new: Package) -> String {
            self.pc(|p| {
                p.next += 1;
                let oem = format!("oem{}.inf", p.next);
                p.packages.push(Package { oem: oem.clone(), staged: "2026-12-28T00:00:00".into(), ..new });
                oem
            })
        }
        fn has(&self, what: &str) -> bool {
            self.pc(|p| p.did.iter().any(|d| d.starts_with(what)))
        }
        fn fail(&self, what: &[&'static str]) {
            self.pc(|p| p.fail = what.to_vec());
        }
    }

    impl Machine for Sim {
        fn load(&self) -> Loaded {
            self.pc(|p| match &p.rec {
                None => Loaded::None,
                Some(Rec::Good(s)) => Loaded::Found(s.clone()),
                Some(Rec::Torn) => Loaded::Unusable("torn".into()),
            })
        }
        fn save(&self, s: &State) -> Done {
            self.pc(|p| p.rec = Some(Rec::Good(s.clone())));
            Ok(())
        }
        fn clear(&self) -> Done {
            self.pc(|p| p.rec = None);
            Ok(())
        }
        fn phones(&self) -> Vec<Node> {
            self.pc(|p| p.phones.clone())
        }
        fn package(&self, oem: &str) -> Option<Package> {
            self.pc(|p| p.packages.iter().find(|p| p.oem == oem).cloned())
        }
        fn libusb_packages(&self) -> Vec<Package> {
            self.pc(|p| p.packages.iter().filter(|p| p.provider == crate::package::PROVIDER).cloned().collect())
        }
        fn apple_packages(&self, hwid: &str) -> Vec<Package> {
            self.pc(|p| p.packages.iter().filter(|p| p.is_apple(hwid)).cloned().collect())
        }
        fn others_on(&self, oem: &str) -> usize {
            self.pc(|p| p.others.iter().filter(|o| *o == oem).count())
        }
        fn others_on_libusb0(&self) -> usize {
            self.pc(|p| p.others.len())
        }
        fn stage_base(&self) -> Result<String, String> {
            self.step("stage_base", "")?;
            Ok(self.stage(base("")))
        }
        fn stage_ours(&self, _: &str) -> Result<(String, String), String> {
            self.pc(|p| p.certs.push("NEW".into()));
            self.step("stage_ours", "")?;
            Ok((self.stage(ours("")), "NEW".into()))
        }
        fn unstage(&self, oem: &str) -> Done {
            self.step("unstage", oem)?;
            self.pc(|p| {
                p.packages.retain(|x| x.oem != oem);
                // Windows falls back to Apple's package
                let apple = p.packages.iter().any(|x| x.is_apple(HW));
                for n in p.phones.iter_mut().filter(|n| n.present && n.inf == oem) {
                    *n = if apple { node(&n.id, true) } else { plain(&n.id) };
                }
            });
            Ok(())
        }
        fn certificates(&self) -> Result<Vec<String>, String> {
            Ok(self.pc(|p| p.certs.clone()))
        }
        fn remove_certificate(&self, t: &str) -> Done {
            self.step("remove_certificate", t)?;
            self.pc(|p| p.certs.retain(|c| c != t));
            Ok(())
        }
        fn delete_key(&self) -> Done {
            self.step("delete_key", "")?;
            self.pc(|p| p.key = false);
            Ok(())
        }
        fn service_exists(&self) -> bool {
            self.pc(|p| p.service)
        }
        fn delete_service(&self) -> Done {
            self.step("delete_service", "")?;
            self.pc(|p| p.service = false);
            Ok(())
        }
        fn force(&self, n: &Node, oem: &str) -> Done {
            self.step("force", oem)?;
            let ours = self.package(oem).is_some_and(|p| p.is_ours());
            self.pc(|p| {
                p.service |= ours;
                let x = p.phones.iter_mut().find(|x| x.id == n.id).unwrap();
                if ours {
                    (x.service, x.inf) = ("libusb0".into(), oem.into());
                } else {
                    *x = Node { inf: oem.into(), ..node(&n.id, true) };
                }
            });
            Ok(())
        }
        // a phone Windows doesn't know gets the package it ranks highest
        fn forget(&self, id: &str) -> Done {
            self.step("forget", "")?;
            self.pc(|p| p.phones.retain(|n| n.id != id));
            Ok(())
        }
        fn set_filters(&self, id: &str, u: &[String], l: &[String]) -> Done {
            self.step("set_filters", &l.join(","))?;
            self.pc(|p| {
                let n = p.phones.iter_mut().find(|n| n.id == id).unwrap();
                (n.upper, n.lower) = (u.to_vec(), l.to_vec());
            });
            Ok(())
        }
        fn settle(&self, _: &str, _: bool) {}
        fn wait_ok(&self, _: &str) -> bool {
            true
        }
        fn rescan(&self) -> Done {
            self.step("rescan", "")
        }
        fn stop_apple(&self) -> bool {
            self.pc(|p| std::mem::replace(&mut p.apple_runs, false))
        }
        fn start_apple(&self) {
            self.pc(|p| p.apple_runs = true);
        }
        fn now(&self) -> String {
            "2026-12-27T12:00:00".into()
        }
    }

    fn log() -> Log {
        Log::new()
    }

    #[test]
    fn bind_release_bind_undo() {
        let s = Sim::new();
        bind(&s, A, "h1", &log()).unwrap();
        assert!(s.a().on_libusb() && s.a().lower.is_empty());
        let r = s.state();
        assert_eq!((r.ms_package_existed, r.filters_removed.len(), r.holder.as_deref()), (Some(false), 1, Some("h1")));
        // staged before the phone was touched
        let did = s.pc(|p| p.did.clone());
        assert!(did.iter().position(|d| d == "stage_ours") < did.iter().position(|d| d.starts_with("set_filters")));
        assert!(release(&s, A, Some("h1"), &log()).unwrap().contains("Apple's driver"));
        assert_eq!((s.a().inf.as_str(), s.pc(|p| p.apple_runs)), ("oem648.inf", true));
        bind(&s, A, "h1", &log()).unwrap();
        assert_eq!(s.pc(|p| p.did.iter().filter(|d| *d == "stage_ours").count()), 1, "one install the second time");
        undo(&s, &log()).unwrap();
        s.clean();
        assert!(!s.a().on_libusb() && s.pc(|p| !p.service && p.packages.len() == 1));
    }

    #[test]
    fn the_older_codes_state_binds_releases_and_undoes() {
        let s = Sim::old();
        bind(&s, A, "h", &log()).unwrap();
        assert!(s.pc(|p| p.did.is_empty()), "bound already");
        release(&s, A, Some("h"), &log()).unwrap();
        assert!(s.has("force oem648.inf"));
        let s = Sim::old();
        undo(&s, &log()).unwrap();
        s.clean();
        assert!(s.has("unstage oem843.inf") && s.has("unstage oem777.inf") && s.has("delete_service"));
        assert!(!s.a().on_libusb());
    }

    // finding 3
    #[test]
    fn an_unplugged_phone_is_forgotten_and_the_result_says_so() {
        for all in [false, true] {
            let s = Sim::old();
            s.pc(|p| p.phones[0].present = false);
            let r = if all { undo(&s, &log()) } else { release(&s, A, None, &log()) };
            assert_eq!(r.unwrap(), NEXT_TIME);
            assert!(s.phones().is_empty() && !s.has("force"));
        }
        let s = Sim::old();
        s.pc(|p| p.phones[0].present = false);
        s.fail(&["forget"]);
        assert!(release(&s, A, None, &log()).is_err());
    }

    /// What Windows chooses for a phone it doesn't know.
    fn plug_in(s: &Sim, id: &str) {
        let mut n = plain(id);
        let best = s.pc(|p| p.packages.iter().filter(|x| x.is_ours() || x.is_apple(HW)).cloned().reduce(|a, b| if b.outranks(&a) { b } else { a }));
        if let Some(b) = best {
            n = if b.is_ours() { Node { service: "libusb0".into(), inf: b.oem, ..n } } else { node(id, true) };
        }
        s.pc(|p| {
            p.phones.retain(|x| x.id != id);
            p.phones.push(n);
        });
    }

    // review 2, A1
    #[test]
    fn no_released_or_new_iphone_gets_our_driver_by_itself() {
        for (apple_text, old_date) in [(None, false), (Some("no score"), true), (Some("no score"), false), (Some("scored"), true)] {
            for present in [true, false] {
                let s = Sim::new();
                s.pc(|p| {
                    p.packages.clear();
                    match apple_text {
                        None => p.phones[0] = plain(A),
                        Some("scored") => p.packages.push(apple("oem648.inf")),
                        _ => p.packages.push(Package { text: HW.into(), ..apple("oem648.inf") }),
                    }
                });
                bind(&s, A, "h", &log()).unwrap();
                if !old_date {
                    s.pc(|p| p.packages.iter_mut().filter(|x| x.is_ours()).for_each(|x| x.version = "01/02/2010,1.4.0.2".into()));
                }
                s.pc(|p| p.phones[0].present = present);
                let r = release(&s, A, None, &log()).unwrap();
                assert_eq!(r.contains("isn't installed"), apple_text.is_none(), "{r}");
                assert_eq!(r.contains("isn't plugged in"), !present, "{r}");
                for id in [A, "new"] {
                    if id != A || !present {
                        plug_in(&s, id);
                    }
                    assert!(!phone(&s, id).unwrap().on_libusb(), "{apple_text:?} {old_date} {present} {id}");
                }
                // it stays for a quick next time only where it can't win
                let stays = apple_text == Some("scored") || (apple_text.is_some() && !old_date);
                assert_eq!(s.pc(|p| p.packages.iter().any(Package::is_ours)), stays);
                bind(&s, A, "h", &log()).unwrap();
            }
        }
    }

    #[test]
    fn a_package_from_the_open_folder_is_made_again() {
        let s = Sim::old();
        bind(&s, A, "h", &log()).unwrap();
        assert!(!s.has("unstage"), "in use: left alone until its release");
        release(&s, A, None, &log()).unwrap();
        assert!(s.has("unstage oem843.inf"));
        bind(&s, A, "h", &log()).unwrap();
        assert!(s.has("stage_ours") && s.state().ms_package_existed.is_some());
        // not in use at the bind: at once
        let s = Sim::old();
        s.pc(|p| p.phones[0] = node(A, true));
        bind(&s, A, "h", &log()).unwrap();
        assert!(s.has("unstage oem843.inf") && s.a().on_libusb() && s.a().inf != "oem843.inf");
    }

    // finding 4
    #[test]
    fn a_failed_undo_keeps_its_record_and_the_next_one_finishes() {
        for f in ["unstage", "remove_certificate", "delete_key", "delete_service", "rescan"] {
            let s = Sim::old();
            s.fail(&[f]);
            // the service goes only after the packages
            let e = undo(&s, &log()).unwrap_err();
            assert!(e.detail.contains(f), "{}", e.detail);
            assert_eq!(s.state().our_package.as_deref(), Some("oem843.inf"));
            s.fail(&[]);
            undo(&s, &log()).unwrap();
            s.clean();
        }
    }

    // finding 5
    #[test]
    fn without_a_record_our_own_things_are_still_found() {
        for rec in [Some(Rec::Torn), None] {
            let s = Sim::old();
            let lose = || s.pc(|p| p.rec = rec.clone());
            lose();
            bind(&s, A, "h", &log()).unwrap();
            lose();
            release(&s, A, None, &log()).unwrap();
            assert!(!s.a().on_libusb());
            lose();
            undo(&s, &log()).unwrap();
            s.clean();
            // whose these are can't be told, so they stay
            assert!(s.package("oem777.inf").is_some() && s.service_exists());
        }
        assert_eq!(undo(&Sim::new(), &log()).unwrap(), "There was nothing to undo.");
    }

    // finding 6, and every value of a forged or stale record
    #[test]
    fn names_and_flags_in_a_record_are_checked_against_what_they_name() {
        let s = Sim::old();
        s.pc(|p| {
            // Windows gave both numbers to somebody else
            p.packages.retain(|x| x.oem == "oem648.inf");
            let sonar = |n: &str| Package { original: "sonar.apo.inf".into(), provider: "SteelSeries".into(), ..base(n) };
            p.packages.extend([sonar("oem777.inf"), sonar("oem843.inf")]);
            p.phones[0] = Node { lower: vec![], ..node(A, true) };
            p.certs.clear();
            p.others = vec!["oem5.inf".into()];
            let mut r: State = serde_json::from_str(OLD).unwrap();
            r.cert_thumbprint = Some("SOMEBODY ELSE'S".into());
            r.filters_removed = vec!["libusb0".into(), "evil.sys".into()];
            p.rec = Some(Rec::Good(r));
        });
        undo(&s, &log()).unwrap();
        for never in ["unstage", "remove_certificate", "delete_service", "set_filters", "force"] {
            assert!(!s.has(never), "{never}");
        }
        // an original driver that isn't Apple's is not put on the phone
        let s = Sim::old();
        let r = State { original_driver: Some("oem777.inf".into()), ..s.state() };
        s.save(&r).unwrap();
        release(&s, A, None, &log()).unwrap();
        assert!(s.has("force oem648.inf") && !s.has("force oem777.inf"));
    }

    #[test]
    fn a_shared_libusb_package_and_service_stay() {
        // staged by another program before us
        let s = Sim::new();
        s.pc(|p| p.packages.push(base("oem50.inf")));
        bind(&s, A, "h", &log()).unwrap();
        assert!(!s.has("stage_base"));
        undo(&s, &log()).unwrap();
        s.clean();
        assert!(s.package("oem50.inf").is_some() && s.service_exists());
        // staged by us, used by another device since
        let s = Sim::old();
        s.pc(|p| p.others = vec!["oem777.inf".into()]);
        undo(&s, &log()).unwrap();
        assert!(s.package("oem777.inf").is_some() && s.service_exists());
        // an older record doesn't say; a package older than the record was there before
        let s = Sim::old();
        s.pc(|p| p.packages.iter_mut().find(|p| p.oem == "oem777.inf").unwrap().staged = "2026-11-01T00:00:00".into());
        undo(&s, &log()).unwrap();
        assert!(s.package("oem777.inf").is_some());
    }

    #[test]
    fn another_programs_libusb_is_left_alone() {
        let s = Sim::new();
        s.pc(|p| {
            p.packages.push(Package { original: "other.inf".into(), signer: "CN=other".into(), ..base("oem60.inf") });
            (p.phones[0].service, p.phones[0].inf) = ("libusb0".into(), "oem60.inf".into());
        });
        assert_eq!(bind(&s, A, "h", &log()).unwrap_err().code, Code::PhoneInUse);
        assert_eq!(release(&s, A, None, &log()).unwrap_err().code, Code::PhoneInUse);
        assert!(s.pc(|p| p.did.is_empty() && p.rec.is_none()));
    }

    // finding 8
    #[test]
    fn an_old_helper_does_not_take_the_phone_from_a_new_one() {
        let s = Sim::new();
        bind(&s, A, "old", &log()).unwrap();
        bind(&s, A, "new", &log()).unwrap();
        release(&s, A, Some("old"), &log()).unwrap();
        assert!(s.a().on_libusb());
        release(&s, A, Some("new"), &log()).unwrap();
        assert!(!s.a().on_libusb());
    }

    /// What `iphone-mcp release` has to find although no phone is on our driver.
    #[test]
    fn a_phone_left_without_apples_filter_is_found_and_given_it_back() {
        let s = Sim::new();
        bind(&s, A, "h", &log()).unwrap();
        // as a helper that was killed leaves it: the filter off, and Apple's driver still on
        s.pc(|p| p.phones[0] = Node { lower: vec![], ..node(A, true) });
        let lost = lost_filter(s.package(&s.a().inf), &s.state(), &s.a());
        assert!(lost);
        release(&s, A, None, &log()).unwrap();
        assert_eq!(s.a().lower, ["AppleLowerFilter"]);
    }

    // finding 9
    #[test]
    fn a_bind_that_stops_half_way_is_undone() {
        for f in ["stage_base", "stage_ours", "force"] {
            let s = Sim::new();
            s.pc(|p| p.key = f == "stage_ours");
            s.fail(&[f]);
            assert!(bind(&s, A, "h", &log()).unwrap_err().detail.contains(f));
            s.clean();
            assert_eq!(s.a(), node(A, true), "{f}");
            assert!(s.pc(|p| p.apple_runs));
        }
        // a second bind that fails gives the phone back and keeps the staged package
        let s = Sim::new();
        bind(&s, A, "h", &log()).unwrap();
        release(&s, A, None, &log()).unwrap();
        s.fail(&["force"]);
        assert!(bind(&s, A, "h", &log()).is_err());
        assert_eq!(s.a(), node(A, true));
    }

    // findings 10 and 12
    #[test]
    fn a_second_iphone_is_refused_while_the_first_is_in_use() {
        let s = Sim::new();
        // an iPad needs another package, which would undo the first
        s.pc(|p| p.phones.extend([node(B, true), Node { hwid: r"USB\VID_05AC&PID_12AB".into(), ..node("C", true) }]));
        bind(&s, A, "h", &log()).unwrap();
        let before = s.pc(|p| p.did.len());
        for other in [B, "C"] {
            let e = bind(&s, other, "h", &log()).unwrap_err();
            assert_eq!(e.code, Code::PhoneInUse);
            assert!(e.user_action.is_some());
        }
        assert_eq!(s.pc(|p| p.did.len()), before);
        assert!(s.a().on_libusb());
        // unplugged, the first makes room
        s.pc(|p| p.phones[0].present = false);
        bind(&s, B, "h", &log()).unwrap();
        assert!(phone(&s, A).is_none());
    }

    #[test]
    fn a_release_that_would_stop_another_phone_fails_instead() {
        let s = Sim::old();
        s.pc(|p| {
            let second = Node { id: B.into(), ..p.phones[0].clone() };
            p.phones.push(second);
        });
        s.fail(&["force"]);
        assert!(release(&s, A, None, &log()).unwrap_err().detail.contains("other iPhone"));
        assert!(!s.has("unstage"));
    }
}
