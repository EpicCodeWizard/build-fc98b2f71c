//! Where pair records come from. They let this PC talk to the phone: never logged, never returned.

use std::sync::Arc;
use std::time::Duration;

use idevice::lockdown::LockdownClient;
use idevice::pairing_file::PairingFile;
use idevice::IdeviceError;
use rustls::pki_types::{pem::PemObject, PrivateKeyDer};
use tracing::subscriber::NoSubscriber;
use usb::lockdown::{pair_record_dir, pair_record_path, store, wipe};

use crate::error::*;

const ANSWER: Duration = Duration::from_secs(10);

/// A place that keeps pair records, as property lists.
pub trait Records: Send + Sync {
    /// The ones to try for this phone, best first.
    fn load(&self, udid: &str) -> Vec<Vec<u8>>;
    /// Phones there may be records for, to look for them over Wi-Fi.
    fn known(&self) -> Vec<String> {
        Vec::new()
    }
    fn save(&self, udid: &str, record: &[u8]) -> Result<(), String>;
    fn forget(&self, udid: &str) -> bool;
    /// The phone refused this record and took another one on the same connection.
    fn dead(&self, _udid: &str, _record: &[u8]) {}
}

/// Ours, encrypted for this Windows user, then the one Apple's software keeps.
pub struct OnThisPc;

fn is_udid(s: &str) -> bool {
    s.len() >= 25 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

impl Records for OnThisPc {
    fn load(&self, udid: &str) -> Vec<Vec<u8>> {
        let apple = is_udid(udid).then(|| std::fs::read(pair_record_path(udid)).ok()).flatten();
        store::load(udid).into_iter().chain(apple).collect()
    }
    fn known(&self) -> Vec<String> {
        // where `usb::lockdown::store` keeps them
        let ours = winbase::setup::sys::local_app_data().map(|d| d.join("iphone-mcp").join("pair"));
        let names = ours.into_iter().chain([pair_record_dir()]).filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
        let mut v: Vec<String> = names.filter_map(|f| Some(f.path().file_stem()?.to_str()?.to_owned())).filter(|n| is_udid(n)).collect();
        v.sort();
        v.dedup();
        v
    }
    fn save(&self, udid: &str, record: &[u8]) -> Result<(), String> {
        store::save(udid, record)
    }
    fn forget(&self, udid: &str) -> bool {
        store::forget(udid)
    }
    /// The capture reads our record first and has no second try, so ours goes. Never one of Apple's.
    fn dead(&self, udid: &str, record: &[u8]) {
        let ours = store::load(udid);
        if ours.as_deref() == Some(record) {
            tracing::info!("trust: the phone took another pair record and refused ours, so ours is removed");
            store::forget(udid);
        }
        ours.into_iter().for_each(|mut b| wipe(&mut b));
    }
}

/// No `Debug` on purpose.
pub(crate) struct Record(pub PairingFile);

impl Record {
    /// None: damaged, or not all written yet. `idevice` logs what is wrong with it, so nothing listens.
    pub fn parse(mut bytes: Vec<u8>) -> Option<Record> {
        let r = tracing::subscriber::with_default(NoSubscriber::default(), || PairingFile::from_bytes(&bytes).ok().map(Record));
        wipe(&mut bytes);
        r.filter(Record::whole)
    }

    /// Its parts fit together. `idevice` panics on a key that isn't its certificate's.
    #[allow(deprecated)] // what `idevice` uses too
    fn whole(&self) -> bool {
        let Ok(key) = PrivateKeyDer::from_pem_slice(&self.0.host_private_key) else { return false };
        let b = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
        let Ok(b) = b.with_safe_default_protocol_versions() else { return false };
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.0.root_certificate.clone()).is_ok() && b.with_root_certificates(roots).with_client_auth_cert(vec![self.0.host_certificate.clone()], key).is_ok()
    }

    /// Starts a session as the host of this record. `not_trusted` also when the phone knows the host but the keys don't
    /// fit: all phones of a PC share Apple's host id, so that is another phone's record, or an old one.
    pub async fn login(&self, l: &mut LockdownClient) -> Result<(), Fail> {
        match tokio::time::timeout(ANSWER, l.start_session(&self.0)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(IdeviceError::Socket(e))) if e.get_ref().is_some_and(|e| e.is::<rustls::Error>()) => Err(not_trusted().into()),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Err(timed_out()),
        }
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        wipe(&mut self.0.host_private_key);
        wipe(&mut self.0.root_private_key);
        self.0.escrow_bag.as_deref_mut().map(wipe);
    }
}
