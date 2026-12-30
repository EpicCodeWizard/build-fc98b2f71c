//! The apps that the AI gets nothing of: not opened, not seen, not touched, no notifications, codes or files. The user's list is
//! a file on this PC that `iphone-mcp apps` changes. No tool writes it. Like the note of a stop, it can't keep out an agent
//! that has a terminal of its own and edits files: that runs with the user's rights.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Blocked from the start, by bundle ID and by the English name. The phone's list of apps has no App Store category, so
/// there is nothing better to go by.
///
/// UNCHECKED: the IDs were written from memory and none was compared with a phone's list of apps. What is really blocked on
/// the user's phone, `iphone-mcp apps blocked` shows from that list, and the user corrects it there.
const IDS: &[(&str, &str)] = &[
    ("com.apple.Passbook", "Wallet"),
    ("com.apple.Health", "Health"),
    ("com.apple.Preferences", "Settings"),
    ("com.apple.Passwords", "Passwords"),
    ("com.1password.1password", "1Password"),
    ("com.agilebits.onepassword-ios", "1Password"),
    ("com.lastpass.ilastpass", "LastPass"),
    ("com.8bit.bitwarden", "Bitwarden"),
    ("com.dashlane.dashlanephonefinal", "Dashlane"),
    ("com.google.Authenticator", "Google Authenticator"),
    ("com.microsoft.azureauthenticator", "Microsoft Authenticator"),
    ("com.duosecurity.DuoMobile", "Duo Mobile"),
    ("com.okta.OktaVerify", "Okta Verify"),
    ("com.authy.authy", "Authy"),
    ("com.yourcompany.PPClient", "PayPal"),
];

/// In a bundle ID or a name: banks, password managers and authenticators that aren't named above. It also catches some that
/// are none of these, which the user can `allow`, and misses a bank whose name says nothing.
const WORDS: &[&str] = &["bank", "sparkasse", "authenticator", "password", "passwort", "keepass"];

/// A new file beside it, moved over it: a reader sees the old one or the new one.
pub(crate) fn replace(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut new = file.as_os_str().to_owned();
    // a name for each file and process: two writers must not meet in it
    new.push(format!(".{}.new", std::process::id()));
    let new = PathBuf::from(new);
    let done = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&new, bytes)).and_then(|()| std::fs::rename(&new, file));
    done.map_err(|e| format!("{} could not be written: {e}", file.display()))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    /// Names or bundle IDs that the user added.
    pub block: Vec<String>,
    /// Those that the user let through although they are blocked from the start.
    pub allow: Vec<String>,
    /// How often `apps block` was typed for a name or bundle ID. A yes given before the last time is over.
    pub revoked: std::collections::BTreeMap<String, u64>,
}

#[derive(Clone, Debug)]
pub struct Blocked {
    on: bool,
    /// None: only what is blocked from the start.
    file: Option<PathBuf>,
}

impl Default for Blocked {
    fn default() -> Blocked {
        Blocked::ours()
    }
}

fn same(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    !plain(a).is_empty() && plain(a) == plain(b)
}

fn has(list: &[String], id: &str, name: &str) -> bool {
    list.iter().any(|e| e.eq_ignore_ascii_case(id) || same(e, name))
}

/// Whether it is blocked from the start.
pub fn standard(id: &str, name: &str) -> bool {
    let words = |s: &str| {
        let s = s.to_lowercase();
        WORDS.iter().any(|w| s.contains(w))
    };
    IDS.iter().any(|(i, n)| i.eq_ignore_ascii_case(id) || same(n, name) || same(n, id)) || words(id) || words(name)
}

/// The app that a link goes into, where its scheme tells that.
pub fn app_of_link(url: &str) -> Option<&'static str> {
    let url = url.trim().to_ascii_lowercase();
    if url.starts_with("https://wallet.apple.com") {
        return Some("com.apple.Passbook");
    }
    Some(match url.split_once(':')?.0 {
        "prefs" | "app-prefs" => "com.apple.Preferences",
        "shoebox" | "wallet" => "com.apple.Passbook",
        "x-apple-health" => "com.apple.Health",
        "otpauth" | "otpauth-migration" | "apple-otpauth" => "com.apple.Passwords",
        "onepassword" | "op" => "com.1password.1password",
        "bitwarden" => "com.8bit.bitwarden",
        "paypal" => "com.yourcompany.PPClient",
        _ => return None,
    })
}

/// For `iphone-mcp apps blocked`.
pub fn from_the_start() -> String {
    let mut names: Vec<&str> = IDS.iter().map(|x| x.1).collect();
    names.dedup();
    format!("{}; and every app with {} in its name or bundle ID", names.join(", "), WORDS.join(", "))
}

impl Blocked {
    /// Of this PC's user, or of a side-by-side test copy.
    pub fn ours() -> Blocked {
        let file = winbase::setup::sys::local_app_data().map(|d| d.join("iphone-mcp").join(winbase::instance::file_name("apps.json")));
        Blocked { on: true, file }
    }

    /// Nothing is blocked.
    pub fn none() -> Blocked {
        Blocked { on: false, file: None }
    }

    pub fn at(file: PathBuf) -> Blocked {
        Blocked { on: true, file: Some(file) }
    }

    /// The list is in use, and what it holds counts. It may hold nothing of the user's own.
    pub fn in_force(&self) -> bool {
        self.on
    }

    /// Err: the file is there and can't be read.
    pub fn list(&self) -> Result<List, String> {
        let Some(f) = &self.file else { return Ok(List::default()) };
        let broken = |e: String| format!("The list of blocked apps, {}, can't be read: {e}", f.display());
        match std::fs::read(f) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| broken(e.to_string())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(List::default()),
            Err(e) => Err(broken(e.to_string())),
        }
    }

    /// Whether this app is blocked. With a list that can't be read, every app is: nobody knows what the user added.
    pub fn holds(&self, id: &str, name: &str) -> bool {
        if !self.on {
            return false;
        }
        let Ok(l) = self.list() else { return true };
        has(&l.block, id, name) || standard(id, name) && !has(&l.allow, id, name)
    }

    /// Why the list from the start, or the user, names this app. Whether the user lets it through is not asked here.
    pub fn why(&self, id: &str, name: &str) -> Option<String> {
        if self.list().is_ok_and(|l| has(&l.block, id, name)) {
            return Some("you added it".into());
        }
        if IDS.iter().any(|(i, n)| i.eq_ignore_ascii_case(id) || same(n, name)) {
            return Some("blocked from the start".into());
        }
        let has_word = |w: &&&str| id.to_lowercase().contains(**w) || name.to_lowercase().contains(**w);
        WORDS.iter().find(has_word).map(|w| format!("its name or bundle ID has \"{w}\""))
    }

    /// Lets the user see what the rules hit among the apps of their phone: those, by bundle ID and name, and no others.
    pub fn saw<'a>(&self, apps: impl Iterator<Item = (&'a str, &'a str)>) {
        let Some(f) = &self.file else { return };
        let hit: Vec<(&str, &str)> = apps.filter(|(id, name)| self.why(id, name).is_some()).collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&hit) {
            // nothing depends on it
            let _ = replace(&f.with_extension("found"), &bytes);
        }
    }

    /// What [`Blocked::saw`] kept last. None: no phone's apps were read yet.
    pub fn found(&self) -> Option<Vec<(String, String)>> {
        let b = std::fs::read(self.file.as_ref()?.with_extension("found")).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// How often the user has blocked this app so far.
    pub fn revoked(&self, id: &str, name: &str) -> u64 {
        let of = |(e, _): &(&String, &u64)| e.eq_ignore_ascii_case(id) || same(e, name);
        self.list().map_or(0, |l| l.revoked.iter().filter(of).map(|x| *x.1).sum())
    }

    /// The apps that a name or bundle ID means, as far as this PC knows them: those of the phone that the rules hit, and
    /// those blocked from the start.
    pub fn known_as(&self, app: &str) -> Vec<(String, String)> {
        let found = self.found().unwrap_or_default();
        let fits = |(id, name): &(&str, &str)| id.eq_ignore_ascii_case(app) || same(name, app);
        let mut v: Vec<(String, String)> = found.iter().map(|a| (a.0.as_str(), a.1.as_str())).filter(fits).map(|a| (a.0.into(), a.1.into())).collect();
        if v.is_empty() {
            v = IDS.iter().copied().filter(fits).map(|a| (a.0.into(), a.1.into())).collect();
        }
        v
    }

    /// Only from `iphone-mcp apps`.
    pub fn set(&self, app: &str, blocked: bool) -> Result<(), String> {
        let app = app.trim();
        if app.is_empty() {
            return Err("name the app, or give its bundle ID".into());
        }
        let Some(f) = &self.file else { return Err("Windows names no folder for its data".into()) };
        let mut l = self.list()?;
        for v in [&mut l.block, &mut l.allow] {
            v.retain(|e| !same(e, app));
        }
        if blocked {
            *l.revoked.entry(app.to_lowercase()).or_default() += 1;
        }
        // written down also for one that is blocked from the start: a block wins, however the app was spelled when it was let through
        if blocked { &mut l.block } else { &mut l.allow }.push(app.into());
        let bytes = serde_json::to_vec_pretty(&l).map_err(|e| e.to_string())?;
        replace(f, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_blocked_from_the_start() {
        for (id, name) in [("com.apple.Passbook", "Wallet"), ("com.apple.Health", "Health"), ("com.apple.Preferences", "Einstellungen"), ("com.apple.Passwords", ""), ("com.google.authenticator", "Authenticator"), ("com.chase.sig", "Chase Bank"), ("de.sparkasse.app", "S-App"), ("", "settings"), ("com.example.x", "My Password Safe")] {
            assert!(standard(id, name), "{id} {name}");
        }
        for (id, name) in [("com.apple.mobilenotes", "Notes"), ("com.apple.mobilecal", "Calendar"), ("com.example.buddy", "Buddy"), ("com.apple.mobilephone", "Phone")] {
            assert!(!standard(id, name), "{id} {name}");
        }
        assert_eq!(app_of_link("App-Prefs:root=General"), Some("com.apple.Preferences"));
        assert_eq!(app_of_link("https://example.com"), None);
    }

    #[test]
    fn the_users_list_adds_and_takes_away() {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let b = Blocked::at(dir.join("apps.json"));
        assert!(b.holds("com.apple.Preferences", "Settings") && !b.holds("com.apple.mobilenotes", "Notes"));
        b.set("notes", true).unwrap();
        b.set("Settings", false).unwrap();
        assert!(b.holds("com.apple.mobilenotes", "Notes") && !b.holds("com.apple.Preferences", "Settings"));
        b.set("Settings", true).unwrap();
        assert!(b.holds("com.apple.Preferences", "Settings"));
        std::fs::write(dir.join("apps.json"), "{ not json").unwrap();
        assert!(b.holds("com.apple.mobilecal", "Calendar") && b.set("x", true).is_err());
        assert!(!Blocked::none().holds("com.apple.Preferences", "Settings"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
