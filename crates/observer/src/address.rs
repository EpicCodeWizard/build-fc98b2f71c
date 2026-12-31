//! What `open_url` may open. It goes through Spotlight, which would take any other words for a search, a contact or a call.

use proto::{Code, Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub enum Address {
    /// The host, without `www.`.
    Web(String),
    /// An app link, with the user's yes: its scheme and what follows.
    Link(String),
}

const CALLS: [&str; 9] = ["tel", "telprompt", "facetime", "facetime-audio", "facetime-prompt", "facetime-audio-prompt", "sip", "sips", "callto"];
/// They would write to somebody, or run something.
const WRITES: [&str; 6] = ["mailto", "sms", "sms-private", "messages", "imessage", "im"];
const NEVER: [&str; 5] = ["javascript", "data", "file", "blob", "about"];

fn bad(why: &str) -> Error {
    Error::new(Code::BadRequest, format!("`open_url` takes a web address such as https://example.com: {why}"))
}

/// Lower case, no spaces, no `https://` and `www.` in front.
fn plain(s: &str) -> String {
    let s: String = s.to_lowercase().chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    s.strip_prefix("www.").unwrap_or(s).to_owned()
}

/// A host name: labels with dots between, the last one no number.
fn host(rest: &str) -> Option<&str> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let h = &rest[..end];
    // a name in front of the host makes one address look like another
    if h.contains('@') {
        return None;
    }
    let h = match h.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        Some(_) => return None,
        None => h,
    };
    let good = |l: &str| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_alphanumeric() || c == '-');
    let last = h.rsplit('.').next().unwrap_or("");
    (h.contains('.') && h.split('.').all(good) && last.chars().count() >= 2 && !last.chars().all(|c| c.is_ascii_digit())).then_some(h)
}

pub fn check(url: &str, confirm: bool) -> Result<Address> {
    let url = url.trim();
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad("it has no spaces or line breaks in it"));
    }
    let web = |rest: &str| host(rest).map(|h| Address::Web(plain(h)));
    let Some((scheme, rest)) = url.split_once(':') else { return web(url).ok_or_else(|| bad("this isn't one")) };
    // `example.com:8080/x` has no scheme
    if scheme.contains('.') && let Some(a) = web(url) {
        return Ok(a);
    }
    let scheme = scheme.to_ascii_lowercase();
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) || !scheme.as_bytes()[0].is_ascii_alphabetic() {
        return Err(bad("this isn't one"));
    }
    let not = |why: &str| Err(Error::new(Code::NotPermitted, why));
    match &*scheme {
        "http" | "https" => rest.strip_prefix("//").and_then(web).ok_or_else(|| bad("this isn't one")),
        s if CALLS.contains(&s) => not("This server places no calls. The user can do that on the iPhone"),
        s if WRITES.contains(&s) => not("Messages and mail are not started by a link. Open the app with `open_app` and write there, and let the user see it before it is sent"),
        s if NEVER.contains(&s) => Err(bad("this kind isn't opened")),
        _ if rest.is_empty() => Err(bad("this isn't one")),
        _ if !confirm => not("A link into an app can start an action there: if the user wants that, call again with `confirm: true`. They are then asked themselves"),
        _ => Ok(Address::Link(plain(url))),
    }
}

/// Whether this text, typed into Spotlight and opened with Return, would go around the limits of `open_url`.
pub fn kept_from(text: &str) -> Option<Error> {
    let (scheme, rest) = text.trim().split_once(':')?;
    let scheme = scheme.trim_end().to_ascii_lowercase();
    let link = scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) && rest.starts_with("//") && !matches!(&*scheme, "http" | "https");
    let known = CALLS.iter().chain(&WRITES).chain(&NEVER).any(|s| *s == scheme);
    (link || known).then(|| Error::new(Code::NotPermitted, "This is a link that can call, write to somebody or start something in an app, so it is not opened through Spotlight. `open_url` says what it can do with it"))
}

/// Whether a line that Spotlight shows is that address, all of it or cut off at the end.
pub fn names(a: &Address, line: &str) -> bool {
    let line = plain(line);
    let (line, cut) = match line.strip_suffix('\u{2026}').or_else(|| line.strip_suffix("...")) {
        Some(l) => (l, true),
        None => (&*line, false),
    };
    match a {
        // the host whole, and then nothing or more of the address: `example.com.evil.net` is another one
        Address::Web(h) => line.strip_prefix(&**h).is_some_and(|r| r.is_empty() || r.starts_with(['/', '?', '#', ':'])) || cut && line.chars().count() >= 12 && h.starts_with(line),
        Address::Link(l) => line == *l || cut && line.chars().count() >= 12 && l.starts_with(line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_pass() {
        let web = |u: &str, h: &str| assert_eq!(check(u, false), Ok(Address::Web(h.into())), "{u}");
        web("https://example.com", "example.com");
        web(" HTTPS://WWW.Example.com/a?b=1#c ", "example.com");
        web("http://example.com:8080/x", "example.com");
        web("example.com", "example.com");
        web("example.com:8080/x", "example.com");
        web("sub.example.co.uk/tel:123", "sub.example.co.uk");
        web("m\u{fc}nchen.de", "m\u{fc}nchen.de");
        web("https://xn--mnchen-3ya.de", "xn--mnchen-3ya.de");
        let code = |u: &str, yes: bool, c: Code| assert_eq!(check(u, yes).unwrap_err().code, c, "{u}");
        for u in ["call Mom", "Mom", "", " ", "example", "notes", "a b.com", "https://", "https:example.com", "http:///x", "https://user@evil.com", "https://bank.com@evil.com", "tel%3A123", "192.168.0.1", "1.5", ".com", "a..b", "https://a.b:c/", "https://exa mple.com", "https://example.com\nx", "javascript:alert(1)", "data:text/html,x", "file:///etc", ":x", "shortcuts:"] {
            code(u, false, Code::BadRequest);
            code(u, true, Code::BadRequest);
        }
        // never, whatever the agent says
        for u in ["tel:123", "TEL:123", "telprompt://1", "facetime:a@b.c", "FaceTime-Audio://1", "sip:x@y", "callto:1", "mailto:a@b.c", "sms:1", "sms:1&body=x"] {
            code(u, true, Code::NotPermitted);
        }
        for u in ["shortcuts://run-shortcut?name=x", "whatsapp://send?text=x", "prefs:root=General", "com.app.x://y"] {
            code(u, false, Code::NotPermitted);
            assert!(matches!(check(u, true), Ok(Address::Link(_))), "{u}");
        }
    }

    #[test]
    fn a_line_has_to_be_that_address() {
        let a = check("https://www.example.com/a/b", false).unwrap();
        for l in ["example.com", "https://www.example.com/a/b", "Example.com", "www.example.com/a", "example.com/a\u{2026}"] {
            assert!(names(&a, l), "{l}");
        }
        for l in ["example.com.evil.net", "notexample.com", "example", "Mom", "Search the Web", "Call example.com", "exam\u{2026}", ""] {
            assert!(!names(&a, l), "{l}");
        }
        let long = check("https://a-very-long-host-name.example.com", false).unwrap();
        assert!(names(&long, "a-very-long-hos\u{2026}") && !names(&long, "a-very-long-hos"));
    }
}
