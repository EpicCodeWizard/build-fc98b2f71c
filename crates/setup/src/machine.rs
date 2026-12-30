//! Windows as a [`Machine`]. Elevated only, except [`Win::phones_known`].

use std::fs::File;

use winbase::setup::pnp;
use winbase::setup::{Log, sys};

use crate::driver::{self, CAT_NAME, INF_NAME, KEY_CONTAINER, PACKAGE, STATE};
use crate::folder::{Folder, Trust};
use crate::package::{self, Package};
use crate::record::{self, Loaded, State};
use crate::sign::{self, Cert, KeyGuard, Scope};
use crate::switch::{Machine, Node};
use crate::apple;

const STORES: [&str; 3] = ["Root", "TrustedPublisher", "My"];

pub struct Win {
    folder: Folder,
}

impl Win {
    pub fn open() -> Result<Win, String> {
        let folder = Folder::open(&sys::program_data(), &STATE, Trust::admins(), true)?.ok_or("no folder for the undo record")?;
        Ok(Win { folder })
    }

    /// The whole tree, once nothing is left to undo. Refuses one that isn't an administrator's.
    pub fn remove_records() -> Result<(), String> {
        let base = Folder::open(&sys::program_data(), &[], Trust::admins(), false)?.ok_or("no ProgramData")?;
        if Folder::open(&sys::program_data(), &STATE[..1], Trust::admins(), false)?.is_some() {
            base.remove(STATE[0])?;
        }
        Ok(())
    }

    pub fn phones_known() -> Vec<Node> {
        let all = pnp::devices(Some("USB"), false).unwrap_or_default();
        all.into_iter()
            .filter_map(|d| {
                let pid = driver::is_apple_parent(&d.instance_id)?;
                let s = pnp::status(&d.instance_id);
                Some(Node {
                    hwid: format!(r"USB\VID_{}&PID_{pid}", driver::APPLE_VID),
                    present: s.present,
                    service: d.service,
                    inf: d.driver_inf,
                    upper: d.upper_filters,
                    lower: d.lower_filters,
                    problem: s.problem,
                    id: d.instance_id,
                })
            })
            .collect()
    }
}

/// `files` (path below the folder, content) in a fresh subfolder, each pinned: nobody can change
/// one between the check and the signature or the driver store.
struct Staging {
    folder: Folder,
    _subs: Vec<Folder>,
    pins: Vec<File>,
}

impl Staging {
    fn new(parent: &Folder, name: &str, files: &[(String, Vec<u8>)]) -> Result<Staging, String> {
        let folder = parent.fresh(name)?;
        let mut s = Staging { _subs: Vec::new(), pins: Vec::new(), folder };
        for (rel, data) in files {
            let pin = match rel.split_once('\\') {
                None => {
                    s.folder.create(rel, data)?;
                    s.folder.pin(rel, data)?
                }
                Some((dir, file)) => {
                    let sub = s.folder.sub(dir)?;
                    sub.create(file, data)?;
                    let pin = sub.pin(file, data)?;
                    s._subs.push(sub);
                    pin
                }
            };
            s.pins.push(pin);
        }
        Ok(s)
    }

    /// Lets go of the files and removes them: the driver store has its own copies.
    fn remove(self, parent: &Folder, name: &str) {
        drop(self);
        let _ = parent.remove(name);
    }
}

/// Our package for one product, signed; its private key is gone again.
fn signed(parent: &Folder, pid: &str, scope: Scope, container: &'static str) -> Result<(Staging, Cert), String> {
    let base = String::from_utf8(driver::bundled("libusb0.inf")?).map_err(|e| e.to_string())?;
    let inf = format!("{}\r\n", driver::make_inf(&base, pid)?);
    let mut files = vec![(INF_NAME.to_string(), inf.into_bytes())];
    for (rel, _) in PACKAGE.iter().filter(|f| f.0.contains('\\')) {
        files.push((rel.to_string(), driver::bundled(rel)?));
    }
    let mut s = Staging::new(parent, "pkg", &files)?;
    let members: Vec<_> = files.iter().map(|f| s.folder.path().join(&f.0)).collect();
    let cat = sign::make_catalog(s.folder.path(), CAT_NAME, &members)?;
    let key = KeyGuard(scope, container);
    key.delete()?;
    let cert = sign::create_code_signing_cert(scope, container)?;
    let r = sign::sign_file(&cat, &cert);
    // before the certificate is trusted anywhere
    key.delete()?;
    r?;
    let data = s.folder.read(CAT_NAME)?.ok_or("the catalog is gone")?;
    let pin = s.folder.pin(CAT_NAME, &data)?;
    s.pins.push(pin);
    Ok((s, cert))
}

impl Machine for Win {
    fn load(&self) -> Loaded {
        record::load(&self.folder)
    }
    fn save(&self, s: &State) -> Result<(), String> {
        record::save(&self.folder, s)
    }
    fn clear(&self) -> Result<(), String> {
        for old in ["pkg", "base"] {
            self.folder.remove(old)?;
        }
        self.folder.remove("iphone-mcp-driver-signing.cer")?;
        record::clear(&self.folder)
    }

    fn phones(&self) -> Vec<Node> {
        Win::phones_known()
    }
    fn package(&self, oem: &str) -> Option<Package> {
        package::read(oem)
    }
    fn libusb_packages(&self) -> Vec<Package> {
        package::staged("LIBUSB0.SYS")
    }
    fn apple_packages(&self, hwid: &str) -> Vec<Package> {
        package::staged(&hwid.to_ascii_uppercase()).into_iter().filter(|p| p.is_apple(hwid)).collect()
    }
    fn others_on(&self, oem: &str) -> usize {
        others(|d| d.driver_inf.eq_ignore_ascii_case(oem))
    }
    fn others_on_libusb0(&self) -> usize {
        others(|d| d.service.eq_ignore_ascii_case("libusb0") || d.filters().iter().any(|f| f.eq_ignore_ascii_case("libusb0")))
    }

    fn stage_base(&self) -> Result<String, String> {
        let mut files = vec![("libusb0.cat".to_string(), driver::bundled("libusb0.cat")?)];
        for (rel, _) in PACKAGE {
            files.push((rel.to_string(), driver::bundled(rel)?));
        }
        let s = Staging::new(&self.folder, "base", &files)?;
        let oem = driver::add_to_store(&s.folder.path().join("libusb0.inf"));
        s.remove(&self.folder, "base");
        oem
    }
    fn stage_ours(&self, hwid: &str) -> Result<(String, String), String> {
        let pid = hwid.rsplit('_').next().unwrap_or_default();
        let (s, cert) = signed(&self.folder, pid, Scope::Machine, KEY_CONTAINER)?;
        let der = cert.encoded();
        let r = ["Root", "TrustedPublisher"]
            .iter()
            .try_for_each(|store| sign::add_public_to_store(Scope::Machine, store, &der))
            .and_then(|()| driver::add_to_store(&s.folder.path().join(INF_NAME)));
        s.remove(&self.folder, "pkg");
        Ok((r?, cert.thumbprint()))
    }
    fn unstage(&self, oem: &str) -> Result<(), String> {
        driver::delete_from_store(oem)
    }
    fn certificates(&self) -> Result<Vec<String>, String> {
        let mut all = Vec::new();
        for s in STORES {
            all.extend(sign::ours_in_store(Scope::Machine, s)?);
        }
        all.sort();
        all.dedup();
        Ok(all)
    }
    fn remove_certificate(&self, thumbprint: &str) -> Result<(), String> {
        STORES.iter().try_for_each(|s| sign::remove_from_store(Scope::Machine, s, thumbprint).map(|_| ()))
    }
    fn delete_key(&self) -> Result<(), String> {
        sign::delete_key(Scope::Machine, KEY_CONTAINER)
    }
    fn service_exists(&self) -> bool {
        sys::service_exists("libusb0")
    }
    fn delete_service(&self) -> Result<(), String> {
        sys::delete_service("libusb0")
    }

    fn force(&self, phone: &Node, oem: &str) -> Result<(), String> {
        driver::force(&phone.id, &phone.hwid, &package::path(oem)).map(|_| ())
    }
    fn forget(&self, id: &str) -> Result<(), String> {
        pnp::forget(id)
    }
    fn set_filters(&self, id: &str, upper: &[String], lower: &[String]) -> Result<(), String> {
        pnp::set_filters(id, upper, lower)
    }
    fn settle(&self, id: &str, libusb0: bool) {
        driver::wait_driver(id, libusb0, 10_000);
    }
    fn wait_ok(&self, id: &str) -> bool {
        pnp::wait_ok(id, 15_000, 250)
    }
    fn rescan(&self) -> Result<(), String> {
        pnp::rescan()
    }
    fn stop_apple(&self) -> bool {
        apple::stop(&Log::new())
    }
    fn start_apple(&self) {
        apple::start(&Log::new());
    }
    fn now(&self) -> String {
        record::local_time(std::time::SystemTime::now())
    }
}

fn others(f: impl Fn(&pnp::Device) -> bool) -> usize {
    // when Windows can't say, assume somebody does
    let Ok(all) = pnp::devices(None, false) else { return 1 };
    all.iter().filter(|d| driver::is_apple_parent(&d.instance_id).is_none() && f(d)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::tests::tmp;

    fn folder(name: &str) -> (std::path::PathBuf, Folder) {
        let base = tmp(name);
        let f = Folder::open(&base, &["d"], Trust::me(), true).unwrap().unwrap();
        (base, f)
    }

    #[test]
    fn staged_files_are_the_known_ones_and_locked() {
        let (base, f) = folder("staging");
        std::fs::create_dir_all(f.path().join(r"pkg\amd64")).unwrap();
        std::fs::write(f.path().join(r"pkg\planted.inf"), b"x").unwrap();
        let s = Staging::new(&f, "pkg", &[("a.inf".into(), b"a".to_vec()), (r"amd64\b.sys".into(), b"b".to_vec())]).unwrap();
        assert!(!s.folder.path().join("planted.inf").exists());
        for p in ["a.inf", r"amd64\b.sys"] {
            assert!(std::fs::write(s.folder.path().join(p), b"evil").is_err());
            assert!(std::fs::remove_file(s.folder.path().join(p)).is_err());
        }
        // the catalog tool can read them all the same
        let members = [s.folder.path().join("a.inf"), s.folder.path().join(r"amd64\b.sys")];
        sign::make_catalog(s.folder.path(), "x.cat", &members).unwrap();
        s.remove(&f, "pkg");
        assert!(!f.path().join("pkg").exists());
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The whole package with a throwaway user key and no certificate store. Run with --ignored.
    #[test]
    #[ignore = "makes and deletes a key of this user"]
    fn signs_the_real_package_and_leaves_no_key() {
        const NAME: &str = "iphone-mcp-test-package";
        let (base, f) = folder("signed");
        let (s, cert) = signed(&f, "12A8", Scope::User, NAME).unwrap();
        assert!(!sign::key_exists(Scope::User, NAME));
        assert_eq!(sign::signer_of(&s.folder.path().join(CAT_NAME)).unwrap(), (sign::SUBJECT.to_string(), cert.thumbprint()));
        assert_eq!(s.pins.len(), 8);
        assert!(std::fs::write(s.folder.path().join(CAT_NAME), b"evil").is_err());
        drop((s, f));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// What an undo would find on this PC: run with --ignored on one with a driver change on
    /// record. Reads only.
    #[test]
    #[ignore = "needs a driver change on this PC; only reads"]
    fn this_pcs_record_names_our_own_things() {
        let p = driver::state_file().expect("a record");
        let s: State = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        let ours = package::read(s.our_package.as_deref().unwrap()).unwrap();
        assert!(ours.is_ours() && ours.covers(&s.hwid), "{} {} {}", ours.original, ours.provider, ours.signer);
        assert_eq!(Some(&ours.thumbprint), s.cert_thumbprint.as_ref());
        let base = package::read(s.ms_package.as_deref().unwrap()).unwrap();
        assert!(base.is_base() && base.staged >= s.created, "{} {} {}", base.original, base.signer, base.staged);
        let apple = package::read(s.original_driver.as_deref().unwrap()).unwrap();
        assert!(apple.is_apple(&s.hwid), "{} {}", apple.provider, apple.signer);
        // as `pnputil /enum-devices /drivers` ranks them
        assert!(apple.outranks(&ours) && !ours.outranks(&apple));
        let trusted = sign::ours_in_store(Scope::Machine, "Root").unwrap();
        assert_eq!(trusted, std::slice::from_ref(&ours.thumbprint));
        let found = package::staged("LIBUSB0.SYS");
        assert!(found.iter().any(|p| p.is_ours()) && found.iter().any(|p| p.is_base()));
        assert_eq!((others(|d| d.driver_inf.eq_ignore_ascii_case(&base.oem)), others(|d| d.service.eq_ignore_ascii_case("libusb0"))), (0, 0));
        assert!(Win::phones_known().iter().any(|n| s.phones().any(|p| p.eq_ignore_ascii_case(&n.id))));
    }
}
