//! What the phone is told about this receiver: feature bits, the two TXT records and `GET /info`.
//!
//! It has to be an Apple TV: on iOS 26.4.2 every other class of device was offered sound only.
//! Hiding the audio bits and the RAOP service takes the PC off the Screen Mirroring list.

use plist::{Dictionary, Value};

use super::plistv::{self, dict, uint};

/// Video, screen (bit 7), audio (9, 11), FairPlay (12, 14), RAOP (30) and the unnamed bits iOS
/// expects, as UxPlay sends them.
const FEATURES: u64 = 0x527F_FEE6;
/// Legacy pairing. Without it iOS never pairs, so there is no PIN.
const PAIRING: u64 = 1 << 27;
const MODEL: &str = "AppleTV3,2";
pub const VERSION: &str = "220.68";
const DISPLAY: &str = "e0ff8a27-6738-3d56-8a16-cc53aacee925";
/// A DNS label holds 63 bytes, and the RAOP one has `<12 hex>@` in front of the name.
const NAME_BYTES: usize = 50;

#[derive(Clone, Debug)]
pub struct Identity {
    pub name: String,
    pub mac: [u8; 6],
    pub pk: [u8; 32],
    pub pi: String,
    pub pin: bool,
}

/// The phone fits its screen in this, in the orientation it has, and encodes exactly that size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Dots would split the DNS label, so they become dashes.
pub fn clean_name(n: &str) -> String {
    let mut out = String::new();
    for c in n.trim().chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > NAME_BYTES {
            break;
        }
        out.push(if c == '.' { '-' } else { c });
    }
    let out = out.trim();
    if out.is_empty() { "iphone-mcp".into() } else { out.into() }
}

type Txt = Vec<(String, String)>;

fn txt(v: &[(&str, &str)]) -> Txt {
    v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

impl Identity {
    pub fn features(&self) -> u64 {
        FEATURES | if self.pin { PAIRING } else { 0 }
    }

    pub fn device_id(&self) -> String {
        self.mac.map(|b| format!("{b:02X}")).join(":")
    }

    /// `<12 hex>@<name>`
    pub fn raop_name(&self) -> String {
        format!("{}@{}", self.mac.map(|b| format!("{b:02X}")).concat(), self.name)
    }

    /// `0xLOW,0xHIGH`
    fn features_text(&self) -> String {
        format!("0x{:X},0x{:X}", self.features() & 0xffff_ffff, self.features() >> 32)
    }

    pub fn airplay_txt(&self) -> Txt {
        txt(&[
            ("deviceid", &self.device_id()),
            ("features", &self.features_text()),
            ("flags", "0x4"),
            ("model", MODEL),
            ("pk", &hex(&self.pk)),
            ("pi", &self.pi),
            ("srcvers", VERSION),
            ("vv", "2"),
            ("pw", if self.pin { "true" } else { "false" }),
        ])
    }

    pub fn raop_txt(&self) -> Txt {
        txt(&[
            ("ch", "2"),
            ("cn", "0,1,2,3"),
            ("da", "true"),
            ("et", "0,3,5"),
            ("vv", "2"),
            ("ft", &self.features_text()),
            ("am", MODEL),
            ("md", "0,1,2"),
            ("rhd", "5.6.0.0"),
            ("pw", if self.pin { "true" } else { "false" }),
            // bit 3: PIN required, bit 7: password required
            ("sf", if self.pin { "0x8c" } else { "0x4" }),
            ("sr", "44100"),
            ("ss", "16"),
            ("sv", "false"),
            ("tp", "UDP"),
            ("txtvers", "1"),
            ("vs", VERSION),
            ("vn", "65537"),
            ("pk", &hex(&self.pk)),
        ])
    }

    fn base(&self) -> Dictionary {
        dict(vec![
            ("deviceID", self.device_id().into()),
            ("macAddress", self.device_id().into()),
            ("features", uint(self.features())),
            ("name", self.name.clone().into()),
            ("pi", self.pi.clone().into()),
            ("pk", Value::Data(self.pk.to_vec())),
            ("model", MODEL.into()),
            ("sourceVersion", VERSION.into()),
            ("vv", uint(2)),
            ("statusFlags", uint(0x44)),
            ("keepAliveLowPower", true.into()),
            ("keepAliveSendStatsAsBody", true.into()),
        ])
    }

    fn full(&self, d: &Display) -> Dictionary {
        let mut r = self.base();
        let (w, h) = (uint(d.width.into()), uint(d.height.into()));
        let display = dict(vec![
            ("uuid", DISPLAY.into()),
            ("widthPhysical", uint(0)),
            ("heightPhysical", uint(0)),
            ("width", w.clone()),
            ("height", h.clone()),
            ("widthPixels", w),
            ("heightPixels", h),
            ("rotation", false.into()),
            // a period in seconds, not a rate
            ("refreshRate", Value::Real(1.0 / d.fps.max(1) as f64)),
            ("maxFPS", uint(d.fps.into())),
            ("overscanned", false.into()),
            ("features", uint(14)),
        ]);
        let each = |f: &dyn Fn(u64) -> Dictionary| Value::Array([100, 101].map(|t| Value::Dictionary(f(t))).to_vec());
        r.insert("displays".into(), Value::Array(vec![Value::Dictionary(display)]));
        r.insert("initialVolume".into(), Value::Real(0.0));
        r.insert(
            "audioFormats".into(),
            each(&|t| dict(vec![("type", uint(t)), ("audioInputFormats", uint(0x3ff_fffc)), ("audioOutputFormats", uint(0x3ff_fffc))])),
        );
        r.insert(
            "audioLatencies".into(),
            each(&|t| dict(vec![("type", uint(t)), ("audioType", "default".into()), ("inputLatencyMicros", uint(0)), ("outputLatencyMicros", uint(0))])),
        );
        r
    }

    /// The answer to a `GET /info`: only TXT data when its body has a `qualifier`, a short form
    /// without a CSeq (what a Bluetooth beacon leads to), everything otherwise.
    pub fn info(&self, d: &Display, uri: &str, body: &[u8], has_cseq: bool) -> Vec<u8> {
        let mut want: Vec<String> = uri.split_once('?').map(|(_, q)| q.split('&').map(str::to_owned).collect()).unwrap_or_default();
        let mut only = false;
        // a body that makes no sense is ignored: the full answer is always safe
        if let Ok(b) = plistv::parse_dict(body)
            && let Some(q) = b.get("qualifier").and_then(Value::as_array)
        {
            want.extend(q.iter().filter_map(Value::as_string).map(str::to_owned));
            only = want.iter().any(|w| w == "txtAirPlay" || w == "txtRAOP");
        }
        let has = |k: &str| want.iter().any(|w| w == k);
        let mut r = match (only, has_cseq) {
            (true, _) => Dictionary::new(),
            (_, false) => self.base(),
            _ => self.full(d),
        };
        if !only || has("txtAirPlay") {
            r.insert("txtAirPlay".into(), Value::Data(txt_rdata(&self.airplay_txt())));
        }
        if has("txtRAOP") {
            r.insert("txtRAOP".into(), Value::Data(txt_rdata(&self.raop_txt())));
        }
        plistv::dict_binary(r)
    }
}

/// Length-prefixed `key=value` strings.
fn txt_rdata(txt: &Txt) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in txt {
        let s = format!("{k}={v}");
        let b = &s.as_bytes()[..s.len().min(255)];
        out.push(b.len() as u8);
        out.extend_from_slice(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: Display = Display { width: 2778, height: 2778, fps: 60 };

    fn ident(pin: bool) -> Identity {
        Identity { name: "PC".into(), mac: [2, 0x11, 0x22, 0x33, 0x44, 0x55], pk: [7; 32], pi: "b08f5a79-db29-4384-b456-a4784d9e6055".into(), pin }
    }

    fn get(v: &Txt, k: &str) -> String {
        v.iter().find(|(x, _)| x == k).unwrap().1.clone()
    }

    #[test]
    fn a_pin_changes_what_is_advertised() {
        let (with, without) = (ident(true), ident(false));
        assert_eq!(get(&with.airplay_txt(), "features"), "0x5A7FFEE6,0x0");
        assert_eq!(get(&without.airplay_txt(), "features"), "0x527FFEE6,0x0");
        assert_eq!((get(&with.raop_txt(), "sf"), get(&with.raop_txt(), "pw")), ("0x8c".into(), "true".into()));
        assert_eq!((get(&without.raop_txt(), "sf"), get(&without.airplay_txt(), "pw")), ("0x4".into(), "false".into()));
        assert_eq!(with.raop_name(), "021122334455@PC");
        assert_eq!(get(&with.airplay_txt(), "model"), "AppleTV3,2");
    }

    #[test]
    fn info_variants() {
        let id = ident(true);
        let read = |uri: &str, body: &[u8], cseq| plistv::parse_dict(&id.info(&BOX, uri, body, cseq)).unwrap();
        let full = read("/info", b"", true);
        let d = full["displays"].as_array().unwrap()[0].as_dictionary().unwrap();
        assert_eq!(d["height"].as_unsigned_integer(), Some(2778));
        assert!((d["refreshRate"].as_real().unwrap() - 1.0 / 60.0).abs() < 1e-9);
        assert!(full.contains_key("audioFormats"));
        let short = read("/info?txtAirPlay&txtRAOP", b"", false);
        assert!(!short.contains_key("displays") && short.contains_key("txtRAOP"));
        let q = plistv::dict_binary(dict(vec![("qualifier", Value::Array(vec!["txtAirPlay".into()]))]));
        let only = read("/info", &q, true);
        assert_eq!(only.len(), 1);
        assert_eq!(only["txtAirPlay"].as_data().unwrap()[1..].iter().take(9).copied().collect::<Vec<_>>(), b"deviceid=");
        assert!(read("/info", b"junk", true).contains_key("displays"));
    }

    #[test]
    fn names_fit_a_label() {
        assert_eq!(clean_name(" My.PC (iphone-mcp)\n"), "My-PC (iphone-mcp)");
        assert_eq!(clean_name("..."), "---");
        assert_eq!(clean_name("  "), "iphone-mcp");
        let long = clean_name(&"\u{e9}".repeat(60));
        assert!(long.len() <= 50 && long.chars().all(|c| c == '\u{e9}'));
    }
}
