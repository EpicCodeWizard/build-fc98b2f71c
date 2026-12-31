//! Another name for each iPhone in what leaves through the relay. Its real id, the UDID, never changes and is the same for every
//! program, so it would tell who this is long after remote access is off.
//!
//! The names are made up anew by each process: after a restart an old one fits no phone, and never another one.

use std::sync::{Mutex, MutexGuard};

use proto::wire::Call;
use rmcp::model::{CallToolResult, ContentBlock};

#[derive(Default)]
pub(crate) struct Aliases(Mutex<Vec<Phone>>);

struct Phone {
    /// Capitals, without the dash that Windows leaves out.
    id: String,
    /// As it was first written: what the observer takes.
    real: String,
    alias: String,
}

/// How the id is written. Newer iPhones have 8 and 16 figures, older ones 40.
fn is_id(word: &str, sure: bool) -> bool {
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    match word.split_once('-') {
        Some((a, b)) => a.len() == 8 && b.len() == 16 && hex(a) && hex(b),
        // in an app the same could be anything, such as the number of a commit
        None => sure && matches!(word.len(), 24 | 40) && hex(word),
    }
}

fn bare(id: &str) -> String {
    id.replace('-', "").to_ascii_uppercase()
}

impl Aliases {
    fn all(&self) -> MutexGuard<'_, Vec<Phone>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn learn(&self, id: &str) {
        let (mut all, bare) = (self.all(), bare(id));
        if !all.iter().any(|p| p.id == bare) {
            let alias = format!("phone-{}", &pipe::win::random_token()[..8]);
            all.push(Phone { id: bare, real: id.into(), alias });
        }
    }

    /// `sure`: the text is about phones, and not taken from the screen of one.
    pub(crate) fn hide(&self, text: &str, sure: bool) -> String {
        text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').filter(|w| is_id(w, sure)).for_each(|w| self.learn(w));
        let mut out = text.to_owned();
        for p in self.all().iter() {
            let dashed = if p.id.len() == 24 { format!("{}-{}", &p.id[..8], &p.id[8..]) } else { p.id.clone() };
            for written in [&dashed, &p.id] {
                out = replaced(&out, written, &p.alias);
            }
        }
        out
    }

    pub(crate) fn hide_in(&self, r: &mut CallToolResult, sure: bool) {
        // an error can name the phones there are
        let sure = sure || r.is_error == Some(true);
        for c in &mut r.content {
            if let ContentBlock::Text(t) = c {
                t.text = self.hide(&t.text, sure);
            }
        }
        if let Some(m) = &mut r.meta {
            let hidden = serde_json::to_string(&m.0).ok().and_then(|s| serde_json::from_str(&self.hide(&s, sure)).ok());
            m.0 = hidden.unwrap_or_default();
        }
    }

    /// The other way round, before the call goes to the observer.
    pub(crate) fn resolve(&self, call: &mut Call) {
        let phone = match call {
            Call::Phones(_) | Call::Scripts { .. } => return,
            // only the terminal of this PC asks for it, by the phone's own id
            Call::CheckUp { .. } => return,
            Call::Setup(a) => &mut a.phone,
            Call::Batch(a) => &mut a.phone,
            Call::Screen(a) => &mut a.phone,
            Call::Apps { phone, .. } | Call::Notifications { phone, .. } | Call::Device { phone, .. } | Call::Logs { phone, .. } => phone,
            Call::Files { phone, .. } | Call::Record { phone, .. } | Call::Media { phone, .. } | Call::Diagnose { phone } => phone,
        };
        if let Some(n) = phone
            && let Some(p) = self.all().iter().find(|p| p.alias.eq_ignore_ascii_case(n.trim()))
        {
            *n = p.real.clone();
        }
    }
}

/// In capitals or not. `what` is ASCII, so that every place found is a whole character.
fn replaced(s: &str, what: &str, with: &str) -> String {
    let (up, mut out, mut at) = (s.to_ascii_uppercase(), String::with_capacity(s.len()), 0);
    while let Some(n) = up[at..].find(what) {
        out.push_str(&s[at..at + n]);
        out.push_str(with);
        at += n + what.len();
    }
    out.push_str(&s[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proto::{BatchArgs, Code, Error};

    const NEW: &str = "ABCDEF01-0123456789ABCDEF";
    const OLD: &str = "00aa00aa00aa00aa00aa00aa00aa00aa00aa00aa";

    #[test]
    fn a_phone_has_another_name_afar_and_is_found_by_it() {
        let a = Aliases::default();
        let s = a.hide(&format!("Mia's iPhone (id {NEW}), \u{e4} {}, old {OLD}", NEW.to_lowercase()), true);
        let alias = a.all()[0].alias.clone();
        assert!(!s.to_uppercase().contains("0123456789ABCDEF") && !s.contains("00aa00aa") && s.matches(&alias).count() == 2 && s.contains('\u{e4}'), "{s}");
        // as Windows writes it
        assert_eq!(a.hide("USB\\VID_05AC&PID_12A8\\ABCDEF010123456789ABCDEF", true), format!("USB\\VID_05AC&PID_12A8\\{alias}"));
        let mut c = Call::Batch(BatchArgs { phone: Some(alias), ..Default::default() });
        a.resolve(&mut c);
        assert!(matches!(&c, Call::Batch(b) if b.phone.as_deref() == Some(NEW)));
        // the names of another process fit none
        let mut c = Call::Diagnose { phone: Some("phone-00000000".into()) };
        a.resolve(&mut c);
        assert!(matches!(&c, Call::Diagnose { phone: Some(p) } if p == "phone-00000000"));
        assert_ne!(Aliases::default().hide(NEW, true), a.hide(NEW, true));
    }

    #[test]
    fn text_from_the_screen_stays_as_it_is_unless_it_is_a_known_id() {
        let a = Aliases::default();
        assert_eq!(a.hide(OLD, false), OLD);
        a.hide(OLD, true);
        assert_ne!(a.hide(OLD, false), OLD);
    }

    #[test]
    fn errors_name_no_id_either() {
        let a = Aliases::default();
        let mut r = crate::render::error(&Error::new(Code::NoPhone, "No phone called 'x'").closest(vec![format!("{OLD} (Mia)"), NEW.into()]));
        a.hide_in(&mut r, false);
        let all = serde_json::to_string(&r).unwrap();
        assert!(!all.contains(OLD) && !all.contains(NEW) && all.matches("phone-").count() >= 4 && all.contains("no_phone"), "{all}");
    }
}
