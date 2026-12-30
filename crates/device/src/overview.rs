//! Everything about the phone in one answer, and the battery's own numbers. A part that is missing is named, never fatal.

use std::time::Duration;

use idevice::diagnostics_relay::DiagnosticsRelayClient;
use idevice::springboardservices::InterfaceOrientation;
use phone::{BatteryHealth, NoCharge, Overview};
use plist::{Dictionary, Value};
use proto::{Code, Result};

use crate::error::*;
use crate::link::{limit, run};
use crate::{int, text, Phone, ANSWER};

/// For each part.
const PART: Duration = Duration::from_secs(3);

fn yes(d: &Dictionary, k: &str) -> Option<bool> {
    d.get(k).and_then(|v| v.as_boolean().or_else(|| v.as_unsigned_integer().map(|n| n != 0)))
}

/// An integer of either sign, or a whole real.
fn number(d: &Dictionary, k: &str) -> Option<i64> {
    let v = d.get(k)?;
    v.as_signed_integer().or_else(|| v.as_real().filter(|r| r.is_finite() && r.abs() < 1e15).map(|r| r as i64))
}

pub(crate) fn fill(o: &mut Overview, root: &Dictionary, region: &Dictionary, battery: &Dictionary, disk: &Dictionary) {
    let f = crate::facts(root, None);
    let some = |s: String| Some(s).filter(|s| !s.is_empty());
    (o.name, o.model, o.ios, o.time) = (some(f.name), some(f.model), some(f.ios), f.time);
    (o.locked, o.bluetooth_address) = (f.locked, f.bluetooth_address);
    o.time_zone = text(root, "TimeZone").and_then(some);
    o.hours_24 = yes(root, "Uses24HourClock");
    (o.language, o.locale) = (text(region, "Language").and_then(some), text(region, "Locale").and_then(some));
    o.percent = int(battery, "BatteryCurrentCapacity").map(|p| p.min(100) as u32);
    (o.charging, o.plugged_in, o.full) = (yes(battery, "BatteryIsCharging"), yes(battery, "ExternalConnected"), yes(battery, "FullyCharged"));
    (o.total_bytes, o.free_bytes) = room(disk);
    o.available_bytes = int(disk, "TotalDataAvailable").filter(|a| o.free_bytes.is_some_and(|f| *a > f));
}

fn room(disk: &Dictionary) -> (Option<u64>, Option<u64>) {
    (int(disk, "TotalDiskCapacity").filter(|n| *n > 0), int(disk, "AmountDataAvailable").or_else(|| int(disk, "TotalDataAvailable")))
}

/// Apple doesn't document the codes. Bit 24 is what users of several tools for Macs found while a charge limit held the
/// level. An iPhone 14 Plus with iOS 26.4.2 gave it at 80 % with 15 W on offer; hours later it gave 0 and charged past
/// 80 %, so it doesn't mean a fixed limit.
fn hold(power: &Dictionary) -> Option<NoCharge> {
    let places = [Some(power), power.get("BatteryData").and_then(Value::as_dictionary)];
    let charger = places.into_iter().flatten().find_map(|d| d.get("ChargerData")?.as_dictionary());
    match number(charger.unwrap_or(power), "NotChargingReason")? {
        0 => None,
        0x100_0000 => Some(NoCharge::Held),
        n => Some(NoCharge::Other(n)),
    }
}

fn missing(o: &Overview) -> Vec<&'static str> {
    [
        ("name", o.name.is_none()),
        ("model", o.model.is_none()),
        ("ios", o.ios.is_none()),
        ("locked", o.locked.is_none()),
        ("percent", o.percent.is_none()),
        ("charging", o.charging.is_none()),
        ("plugged_in", o.plugged_in.is_none()),
        ("full", o.full.is_none()),
        ("total_bytes", o.total_bytes.is_none()),
        ("free_bytes", o.free_bytes.is_none()),
        ("orientation", o.orientation.is_none()),
        ("language", o.language.is_none()),
        ("locale", o.locale.is_none()),
        ("hours_24", o.hours_24.is_none()),
        ("time_zone", o.time_zone.is_none()),
        ("time", o.time.is_none()),
    ]
    .into_iter()
    .filter_map(|(n, m)| m.then_some(n))
    .collect()
}

/// The keys moved between iOS versions, so each is looked for on the entry itself and then in its `BatteryData`.
/// What can't be true for an iPhone is left out: `FullChargeCapacity` can be 100, which is a percentage.
pub(crate) fn health(power: &Dictionary, pack: Option<&Dictionary>) -> BatteryHealth {
    let places: Vec<&Dictionary> = [Some(power), pack].into_iter().flatten().flat_map(|d| [Some(d), d.get("BatteryData").and_then(Value::as_dictionary)]).flatten().collect();
    let find = |k: &str, fits: &dyn Fn(i64) -> bool| places.iter().filter_map(|d| number(d, k)).find(|n| fits(*n));
    let design = find("DesignCapacity", &|n| (500..=20_000).contains(&n));
    let full = ["NominalChargeCapacity", "AppleRawMaxCapacity", "FullChargeCapacity"].iter().find_map(|k| {
        find(k, &|n| match design {
            Some(d) => (0.3..=1.2).contains(&(n as f64 / d as f64)),
            None => (500..=20_000).contains(&n),
        })
    });
    BatteryHealth {
        cycles: find("CycleCount", &|n| (0..100_000).contains(&n)).map(|n| n as u32),
        design_mah: design.map(|n| n as u32),
        full_mah: full.map(|n| n as u32),
        celsius: find("Temperature", &|n| (-4000..=10_000).contains(&n) && n != 0).map(|n| n as f32 / 100.0),
        millivolts: find("Voltage", &|n| (2000..=6000).contains(&n)).map(|n| n as u32),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Storage,
    /// The volume as the file service sees it.
    Volume,
    Battery,
    Power,
}

fn numbers(d: &Dictionary, words: &[&str], depth: u8, out: &mut Vec<(String, i64)>, other: &mut i64) {
    for (k, v) in d {
        // a negative current comes as a huge number
        let n = v.as_boolean().map(i64::from).or_else(|| v.as_signed_integer()).or_else(|| v.as_unsigned_integer().map(|n| n as i64));
        match (n, v.as_dictionary()) {
            (_, Some(d)) if depth < 4 => numbers(d, words, depth + 1, out, other),
            (Some(n), _) if words.iter().any(|w| k.contains(w)) && !k.contains("erial") && !k.contains("ID") => out.push((k.clone(), n)),
            _ => *other += 1,
        }
    }
}

impl Phone {
    /// One domain of lockdown, or nothing. Asked one after the other, as they share a session.
    async fn values(&self, domain: Option<&str>) -> std::result::Result<Dictionary, proto::Error> {
        let v = tokio::time::timeout(PART, self.link.lockdown(async |l| l.get_value(None, domain).await)).await;
        v.map_err(|_| timed_out().error())?.map(|v| v.into_dictionary().unwrap_or_default())
    }

    pub(crate) async fn whole(&self) -> Result<Overview> {
        let lockdown = async {
            // a phone that isn't there, doesn't trust us or is locked has nothing to say at all
            let root = match self.values(None).await {
                Err(e) if matches!(e.code, Code::NoPhone | Code::PhoneNotReady | Code::NotTrusted | Code::PhoneLocked) => return Err(e),
                r => r.unwrap_or_default(),
            };
            // half an answer from a phone that left meanwhile would look like one that keeps things to itself
            let left = |e: &proto::Error| matches!(e.code, Code::NoPhone | Code::PhoneNotReady | Code::NotTrusted);
            let mut more: [Dictionary; 3] = Default::default();
            let mut failed = false;
            for (d, name) in more.iter_mut().zip(["com.apple.international", "com.apple.mobile.battery", "com.apple.disk_usage"]) {
                match self.values(Some(name)).await {
                    Ok(v) => *d = v,
                    Err(e) if left(&e) => return Err(e),
                    Err(_) => failed = true,
                }
            }
            // a part may have run out of its time before it was clear that nobody is there
            if failed {
                if let Err(e) = self.link.lockdown(async |l| l.get_value(Some("ProductVersion"), None).await).await {
                    if left(&e) {
                        return Err(e);
                    }
                }
            }
            Ok((root, more))
        };
        let turned = async {
            let ask = async { limit(PART, self.springboard().await?.get_interface_orientation()).await };
            match tokio::time::timeout(PART * 2, ask).await {
                Ok(Ok(o)) => turns(o),
                _ => None,
            }
        };
        let (values, orientation) = tokio::join!(lockdown, turned);
        let (root, [region, battery, disk]) = values?;
        let mut o = Overview { udid: self.udid().into(), orientation, ..Overview::default() };
        fill(&mut o, &root, &region, &battery, &disk);
        if o.total_bytes.is_none() || o.free_bytes.is_none() {
            // both from one place: they are about different volumes
            if let Ok(Ok((Some(total), Some(free)))) = tokio::time::timeout(PART, self.volume()).await {
                (o.total_bytes, o.free_bytes) = (Some(total), Some(free));
            }
        }
        if (o.plugged_in, o.charging) == (Some(true), Some(false)) && o.full != Some(true) {
            let power = async {
                let mut d = DiagnosticsRelayClient::new(self.link.plists("com.apple.mobile.diagnostics_relay").await.ok()?);
                limit(PART, d.ioregistry(None, None, Some("IOPMPowerSource"))).await.ok()?
            };
            o.no_charge = tokio::time::timeout(PART, power).await.ok().flatten().and_then(|d| hold(&d));
        }
        o.missing = missing(&o);
        Ok(o)
    }

    /// Not every iPhone answers with `com.apple.disk_usage`. The file service knows its volume, which is a little smaller
    /// than what the iPhone is sold with.
    pub(crate) async fn room(&self) -> Result<(Option<u64>, Option<u64>)> {
        match self.values(Some("com.apple.disk_usage")).await.map(|d| room(&d)) {
            Ok((Some(total), Some(free))) => Ok((Some(total), Some(free))),
            _ => self.volume().await,
        }
    }

    async fn volume(&self) -> Result<(Option<u64>, Option<u64>)> {
        self.link.again(async || self.files(None).await?.disk().await).await
    }

    /// For checks on a real phone: how this iPhone answers for its storage and its charging. Names of keys that say what
    /// they are about, with numbers only, and `ms`, how long it took. Anything else is counted as `other`.
    pub fn raw_numbers(&self, about: About) -> Result<Vec<(String, i64)>> {
        let t = std::time::Instant::now();
        let (domain, words): (_, &[&str]) = match about {
            About::Storage => ("com.apple.disk_usage", &["Total", "Available", "Capacity", "Reserved"]),
            About::Volume => {
                let (all, free) = run(self.volume())?;
                let n = |k: &str, v: Option<u64>| v.map(|v| (k.to_owned(), v as i64));
                let ms = Some(("ms".to_owned(), t.elapsed().as_millis() as i64));
                return Ok([n("FSTotalBytes", all), n("FSFreeBytes", free), ms].into_iter().flatten().collect());
            }
            About::Battery => ("com.apple.mobile.battery", &["Battery", "harg", "External"]),
            About::Power => ("", &["harg", "External", "Amperage", "Watts", "AdapterVoltage", "AdapterCurrent", "CurrentCapacity", "MaxCapacity"]),
        };
        let d = run(async {
            if domain.is_empty() {
                let power = async || {
                    let mut d = DiagnosticsRelayClient::new(self.link.plists("com.apple.mobile.diagnostics_relay").await?);
                    limit(ANSWER, d.ioregistry(None, None, Some("IOPMPowerSource"))).await
                };
                return Ok(self.link.again(power).await?.unwrap_or_default());
            }
            let v = self.link.lockdown(async |l| l.get_value(None, Some(domain)).await).await?;
            Ok(v.into_dictionary().unwrap_or_default())
        })?;
        let (mut out, mut other) = (Vec::new(), 0);
        numbers(&d, words, 0, &mut out, &mut other);
        out.truncate(60);
        out.extend([("other".into(), other), ("ms".into(), t.elapsed().as_millis() as i64)]);
        Ok(out)
    }

    pub(crate) async fn battery_numbers(&self) -> Result<BatteryHealth> {
        let entry = async |class: &str| {
            self.link
                .again(async || {
                    let mut d = DiagnosticsRelayClient::new(self.link.plists("com.apple.mobile.diagnostics_relay").await?);
                    limit(ANSWER, d.ioregistry(None, None, Some(class))).await
                })
                .await
        };
        let power = entry("IOPMPowerSource").await?.unwrap_or_default();
        let mut h = health(&power, None);
        // newer versions keep some of it only here; without it the rest still counts
        if h.celsius.is_none() || h.full_mah.is_none() || h.design_mah.is_none() {
            if let Ok(Some(pack)) = entry("AppleSmartBatteryPack").await {
                h = health(&power, Some(&pack));
            }
        }
        if h == BatteryHealth::default() {
            return Err(refused("This iPhone does not give its battery's numbers."));
        }
        Ok(h)
    }
}

/// None: the phone doesn't know, for example when it lies flat.
pub(crate) fn turns(o: InterfaceOrientation) -> Option<u8> {
    match o {
        InterfaceOrientation::Unknown => None,
        InterfaceOrientation::Portrait => Some(0),
        InterfaceOrientation::PortraitUpsideDown => Some(2),
        // named after where the home button would be: right means turned to the left
        InterfaceOrientation::LandscapeRight => Some(3),
        InterfaceOrientation::LandscapeLeft => Some(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(kv: &[(&str, Value)]) -> Dictionary {
        kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn why_it_does_not_charge() {
        let with = |n: i64| [("ChargerData".to_owned(), Value::Dictionary([("NotChargingReason".to_owned(), Value::from(n))].into_iter().collect()))].into_iter().collect::<Dictionary>();
        assert_eq!((hold(&with(16_777_216)), hold(&with(0)), hold(&Dictionary::new())), (Some(NoCharge::Held), None, None));
        // more than that one bit may mean more than that
        assert_eq!((hold(&with(16)), hold(&with(0x100_0010))), (Some(NoCharge::Other(16)), Some(NoCharge::Other(0x100_0010))));
        let inside: Dictionary = [("BatteryData".to_owned(), Value::Dictionary(with(16_777_216)))].into_iter().collect();
        assert_eq!(hold(&inside), Some(NoCharge::Held));
    }

    #[test]
    fn battery_of_old_and_new_versions() {
        let old = dict(&[("DesignCapacity", 2815.into()), ("NominalChargeCapacity", 2540.into()), ("CycleCount", 612.into()), ("Temperature", 2710.into()), ("Voltage", 4110.into())]);
        assert_eq!(health(&old, None), BatteryHealth { cycles: Some(612), design_mah: Some(2815), full_mah: Some(2540), celsius: Some(27.1), millivolts: Some(4110) });
        // 27.0: the capacities are one level down, and a percentage has the old name
        let data = dict(&[("DesignCapacity", 3329.into()), ("AppleRawMaxCapacity", 3397.into())]);
        let new = dict(&[("FullChargeCapacity", 100.into()), ("CycleCount", 12.into()), ("Voltage", 4200.into()), ("BatteryData", Value::Dictionary(data))]);
        let h = health(&new, None);
        assert_eq!((h.design_mah, h.full_mah, h.celsius), (Some(3329), Some(3397), None));
        // 27.2: the temperature only in the pack
        let pack = dict(&[("BatteryData", Value::Dictionary(dict(&[("Temperature", 2629.into())])))]);
        assert_eq!(health(&new, Some(&pack)).celsius, Some(26.29));
    }

    #[test]
    fn nonsense_is_left_out() {
        let d = dict(&[("DesignCapacity", 5.into()), ("NominalChargeCapacity", (-3).into()), ("CycleCount", "x".into()), ("Temperature", Value::Real(f64::NAN)), ("Voltage", u64::MAX.into()), ("BatteryData", Value::Array(vec![]))]);
        assert_eq!(health(&d, None), BatteryHealth::default());
        let d = dict(&[("DesignCapacity", 3000.into()), ("NominalChargeCapacity", 9000.into())]);
        assert_eq!(health(&d, None).full_mah, None);
    }

    #[test]
    fn missing_parts_are_named() {
        let mut o = Overview::default();
        let none = Dictionary::new();
        fill(&mut o, &dict(&[("DeviceName", "x".into()), ("ProductVersion", 5.into())]), &none, &dict(&[("BatteryCurrentCapacity", 250.into())]), &none);
        let m = missing(&o);
        assert!(!m.contains(&"name") && !m.contains(&"percent") && o.percent == Some(100));
        assert!(m.contains(&"ios") && m.contains(&"free_bytes") && m.contains(&"orientation") && m.len() == 14);
    }
}
