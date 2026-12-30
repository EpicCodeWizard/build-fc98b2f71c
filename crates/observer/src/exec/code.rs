//! A one-time code goes from a notification into its field, and nowhere else: not into a result, not into a log. What it
//! looks like on the screen afterwards is painted over in all that leaves the observer.

use std::sync::Mutex;

use phone::{OneTimeCode, Picture, Planes};

use super::field::{alike, not_confirmed};
use super::*;

/// For so long the screen is searched for the code before anything of it is shown.
const HIDDEN: Duration = Duration::from_secs(600);
/// Painted pictures have numbers of their own: the plain one with the same number may lie encoded in a cache.
const PAINTED: u64 = 1 << 40;
/// More of the screen than this changed: another page.
const OTHER_PAGE: f32 = 0.35;
/// For one character to show in its box.
const SHOWS: Duration = Duration::from_millis(1500);

/// The code as a reader may take it: letters and digits only, those that look alike as one.
struct Hidden(Vec<char>);

impl Drop for Hidden {
    fn drop(&mut self) {
        winbase::wipe(&mut self.0);
    }
}

pub(crate) struct Secret {
    code: Hidden,
    until: Instant,
    /// The field, and what the page looked like.
    field: Rect,
    page: Shown,
}

fn sign(c: char) -> Option<char> {
    c.is_alphanumeric().then(|| match alike(c) {
        'S' | 's' => '5',
        'B' => '8',
        c => c.to_ascii_lowercase(),
    })
}

/// Off by one sign at most: read wrong, or left out.
fn near(a: &[char], code: &[char]) -> bool {
    if a.len() == code.len() {
        return a.iter().zip(code).filter(|(a, b)| a != b).count() <= 1;
    }
    a.len() + 1 == code.len() && (0..code.len()).any(|i| code[..i] == a[..i] && code[i + 1..] == a[i..])
}

/// Which signs of `s` may be the code.
fn hits(s: &[char], code: &[char]) -> Vec<bool> {
    let mut out = vec![false; s.len()];
    for n in [code.len(), code.len().saturating_sub(1)] {
        if n < 3 || s.len() < n {
            continue;
        }
        for i in 0..=s.len() - n {
            if near(&s[i..i + n], code) {
                out[i..i + n].fill(true);
            }
        }
    }
    out
}

impl Secret {
    fn new(code: &str, field: Rect, page: Shown) -> Secret {
        Secret { code: Hidden(code.chars().filter_map(sign).collect()), until: Instant::now() + HIDDEN, field, page }
    }

    /// The code in a text as dots. None: it isn't in there.
    pub(crate) fn scrub(&self, s: &str) -> Option<String> {
        let at: Vec<(usize, char)> = s.chars().enumerate().filter_map(|(i, c)| Some((i, sign(c)?))).collect();
        let hit = hits(&at.iter().map(|a| a.1).collect::<Vec<_>>(), &self.code.0);
        let gone: HashSet<usize> = at.iter().zip(&hit).filter(|(_, h)| **h).map(|(a, _)| a.0).collect();
        (!gone.is_empty()).then(|| s.chars().enumerate().map(|(i, c)| if gone.contains(&i) { '\u{2022}' } else { c }).collect())
    }

    fn scrub_all(&self, v: &mut serde_json::Value) {
        use serde_json::Value::*;
        match v {
            String(s) => {
                if let Some(t) = self.scrub(s) {
                    *s = t;
                }
            }
            Array(a) => a.iter_mut().for_each(|v| self.scrub_all(v)),
            Object(o) => o.values_mut().for_each(|v| self.scrub_all(v)),
            _ => {}
        }
    }

    /// Where it may stand in a picture: in one line, or in boxes side by side.
    fn places(&self, lines: &[TextLine], f: &Frame) -> Vec<Rect> {
        let p = f.planes();
        let mut out = Vec::new();
        let same = self.page.size == (p.width, p.height) && vision::changed_boxes(self.page.thumb(), Thumb::of(&**f)).iter().filter(|r| r.intersect(&self.field).is_empty()).map(Rect::area).sum::<f32>() < OTHER_PAGE * (p.width * p.height) as f32;
        if same {
            out.push(self.field);
        }
        let mut rows: Vec<Vec<&TextLine>> = Vec::new();
        for l in lines {
            let level = |r: &&mut Vec<&TextLine>| (r[0].bounds.center().1 - l.bounds.center().1).abs() < 0.5 * r[0].bounds.h.max(l.bounds.h);
            match rows.iter_mut().find(level) {
                Some(r) => r.push(l),
                None => rows.push(vec![l]),
            }
        }
        for mut r in rows {
            r.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
            let all: Vec<(usize, char)> = r.iter().enumerate().flat_map(|(i, l)| l.text.chars().filter_map(sign).map(move |c| (i, c))).collect();
            let hit = hits(&all.iter().map(|a| a.1).collect::<Vec<_>>(), &self.code.0);
            out.extend(all.iter().zip(hit).filter(|(_, h)| *h).map(|(a, _)| r[a.0].bounds));
        }
        // a code that wraps
        let joined: Vec<(usize, char)> = lines.iter().enumerate().flat_map(|(i, l)| l.text.chars().filter_map(sign).map(move |c| (i, c))).collect();
        let hit = hits(&joined.iter().map(|a| a.1).collect::<Vec<_>>(), &self.code.0);
        out.extend(joined.iter().zip(hit).filter(|(_, h)| *h).map(|(a, _)| lines[a.0].bounds));
        let pt = vision::point_scale(p.width, p.height);
        out.into_iter().map(|r| r.grow(4.0 * pt)).collect()
    }
}

/// A picture with places painted over.
struct Painted {
    id: u64,
    at: Instant,
    size: (u32, u32),
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    thumb: (Vec<u8>, usize, usize),
}

impl Painted {
    fn new(f: &Frame, areas: &[Rect]) -> Painted {
        let p = f.planes();
        let (w, h) = (p.width as usize, p.height as usize);
        let plane = |px: &[u8], stride: usize, w: usize, h: usize, k: f32, c: u8| {
            let mut out: Vec<u8> = (0..h).flat_map(|r| &px[r * stride..][..w]).copied().collect();
            for a in areas {
                let to = |v: f32, most: usize| (v.max(0.0) as usize).min(most);
                let (x0, x1) = (to((a.x * k).floor(), w), to((a.right() * k).ceil(), w));
                (to((a.y * k).floor(), h)..to((a.bottom() * k).ceil(), h)).for_each(|r| out[r * w + x0..r * w + x1.max(x0)].fill(c));
            }
            out
        };
        let (t, tw, th) = f.thumb();
        Painted {
            id: f.id() + PAINTED,
            at: f.at(),
            size: (p.width, p.height),
            y: plane(p.y, p.stride_y, w, h, 1.0, 90),
            u: plane(p.u, p.stride_u, w / 2, h / 2, 0.5, 128),
            v: plane(p.v, p.stride_v, w / 2, h / 2, 0.5, 128),
            thumb: (plane(t, tw, tw, th, 0.125, 90), tw, th),
        }
    }
}

impl Picture for Painted {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        self.at
    }
    fn planes(&self) -> Planes<'_> {
        let w = self.size.0 as usize;
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: self.size.0, height: self.size.1 }
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.thumb.0, self.thumb.1, self.thumb.2)
    }
}

/// The codes that were typed on one phone, each for as long as it has to stay hidden. The newest is the last.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Vec<Secret>>);

impl Kept {
    fn each(&self, f: impl FnMut(&Secret)) {
        let mut k = lock(&self.0);
        k.retain(|s| s.until > Instant::now());
        k.iter().for_each(f);
    }

    pub(crate) fn any(&self) -> bool {
        let mut n = 0;
        self.each(|_| n += 1);
        n > 0
    }

    /// Any answer of any tool, before it leaves.
    pub(crate) fn clean(&self, r: &mut Result<Answer>) {
        self.each(|s| match r {
            Ok(a) => s.scrub_all(&mut a.body),
            Err(e) => {
                let each = std::iter::once(&mut e.detail).chain(&mut e.closest).chain(&mut e.user_action);
                each.for_each(|t| if let Some(c) = s.scrub(t) { *t = c });
            }
        });
    }
}

impl Unit {
    /// `f` as it may be shown and read out. An error rather than a picture that nobody checked.
    pub(crate) fn presentable(&self, f: Frame) -> Result<Frame> {
        if !self.code.any() {
            return Ok(f);
        }
        let lines = self.read(&f)?;
        let mut hide = Vec::new();
        self.code.each(|s| hide.extend(s.places(&lines, &f)));
        Ok(Arc::new(Painted::new(&f, &hide)))
    }
}

impl Exec<'_> {
    fn newest_code(&mut self, app: &str, most: Duration) -> Result<OneTimeCode> {
        self.u.inbox()?.code(app, most, self.ask.cancelled)
    }

    pub(super) fn type_code(&mut self, into: Option<&Target>, app: &str, confirm: bool, most: Duration) -> Result<()> {
        let Some(t) = into else { return Err(Error::new(Code::BadRequest, "Name the field with `into`, so that the code can be kept out of what is shown")) };
        if !confirm {
            return Err(Error::new(Code::NotPermitted, "Typing a one-time code signs somebody in: if the user wants that, call again with `confirm: true`. They are then asked themselves. Nothing was typed"));
        }
        if self.u.eyes.recording().is_some() {
            return Err(Error::new(Code::NotPermitted, "A recording is running, and the code would be in it. Stop it first. Nothing was typed"));
        }
        self.core.app_refused(self.ask.client.id, self.u, app)?;
        self.not_locked()?;
        // the field first: without one the code isn't even asked for
        let mut into = self.find_field(t, Duration::from_millis(3000))?;
        if into.field.sure == 0.0 {
            return Err(Error::new(Code::TargetNotFound, "No field was recognised there, so the code could not be hidden in the picture. Nothing was typed"));
        }
        self.ask_about(proto::approve::Act::Allow, format!("Type the newest one-time code of {app} into '{}', which signs somebody in", into.name))?;
        let code = self.newest_code(app, most)?;
        self.core.sent_refused(self.ask.client.id, self.u, &code.app_id, &code.app)?;
        // waiting may have taken a while
        into = self.find_field(t, Duration::from_millis(3000))?;
        let f = self.now()?;
        let n = code.code.chars().count();
        let b = into.field.bounds;
        let whole = if into.field.parts > 1 { self.row_of(&b, &f) } else { b };
        lock(&self.u.code.0).push(Secret::new(&code.code, whole, Shown::new(&*f, self.u.default_map(&f), false)));
        let done = self.put_code(&mut into, &code, whole);
        // what is on the screen from here on is another page than the one before the first digit
        let g = self.now()?;
        let still = share(&f, &g) < OTHER_PAGE;
        if let Some(s) = lock(&self.u.code.0).last_mut().filter(|_| still) {
            s.page = Shown::new(&*g, self.u.default_map(&g), false);
        }
        let said = done?;
        self.notes.push(format!("The code of {} ({} s old, {n} characters) was typed into '{}'{said}", code.app, code.age.as_secs(), into.name));
        Ok(())
    }

    /// The boxes that stand in a row with the first one.
    fn row_of(&self, b: &Rect, f: &Frame) -> Rect {
        Rect::new(0.0, b.y, size_of(f).0 as f32, b.h)
    }

    /// Says what the screen shows of it, without a digit.
    fn put_code(&mut self, into: &mut super::field::Into, code: &OneTimeCode, whole: Rect) -> Result<&'static str> {
        let n = code.code.chars().count();
        let parts = into.field.parts;
        if parts > 1 && parts != n {
            return Err(Error::new(Code::BadRequest, format!("'{}' has {parts} boxes, and the code has {n} characters. Nothing was typed", into.name)));
        }
        let start = self.now()?;
        self.take_focus(into)?;
        self.clear_view()?;
        for (i, c) in code.code.chars().enumerate() {
            self.app_still_shows()?;
            let before = self.now()?;
            let s = c.to_string();
            self.input(false, move |h| h.text(&s)).map_err(|e| Error { detail: format!("{} of {n} characters were typed, then the input failed", i), closest: Vec::new(), retryable: false, ..e })?;
            self.cause = Cause::Text;
            // each has to show before the next: the focus moves on by itself from box to box, and the last one may lead away
            let end = Instant::now() + SHOWS;
            let mut last_look = false;
            loop {
                let f = self.now()?;
                if differs_in(Thumb::of(&*before), &*f, whole, &self.path) || size_of(&f) != into.size {
                    break;
                }
                if !last_look && Instant::now() >= end {
                    last_look = true;
                    continue;
                }
                if last_look {
                    return Err(not_confirmed(format!("Character {} of {n} did not show up in '{}'. Nothing more was typed", i + 1, into.name)));
                }
                self.pump(end.saturating_duration_since(Instant::now()))?;
            }
            if i + 1 < n {
                let f = self.now()?;
                if size_of(&f) != into.size || share(&start, &f) > OTHER_PAGE {
                    return Err(not_confirmed(format!("The page changed after {} of {n} characters. Nothing more was typed", i + 1)));
                }
            }
        }
        self.settle()?;
        let f = self.now()?;
        let gone = into.target.text.is_some() && self.field_in(&into.target.clone(), &f)?.is_err();
        if gone || size_of(&f) != into.size || share(&start, &f) > OTHER_PAGE {
            return Ok(", and the page moved on");
        }
        let lines = self.lines(&f)?;
        let mut row: Vec<_> = lines.iter().filter(|l| whole.contains(l.bounds.center())).collect();
        row.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        let got: Vec<char> = row.iter().flat_map(|l| l.text.chars()).filter_map(sign).collect();
        let want = Hidden(code.code.chars().filter_map(sign).collect());
        Ok(if got == want.0 { ", and it reads back the same" } else if got.len() == n || got.is_empty() { ". It can't be read back for sure" } else { ". It doesn't read back the same: look whether the page took it" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(code: &str) -> Secret {
        let f: Frame = Arc::new(Painted { id: 1, at: Instant::now(), size: (64, 64), y: vec![0; 4096], u: vec![0; 1024], v: vec![0; 1024], thumb: (vec![0; 64], 8, 8) });
        Secret::new(code, Rect::new(8.0, 8.0, 16.0, 8.0), Shown::new(&*f, Map::new(Rect::new(0.0, 0.0, 64.0, 64.0), 64, 64), false))
    }

    #[test]
    fn no_spelling_of_the_code_gets_out() {
        let s = secret("482913");
        for t in ["482913", "Your code is 482-913.", "4 8 2 9 1 3", "482 913 ends", "x482913x", "48291E", "482973", "48913", "4829I3"] {
            let out = s.scrub(t).unwrap_or_else(|| panic!("{t}"));
            assert!(!out.contains("4829") && !out.contains("8291") && out.contains('\u{2022}'), "{t}: {out}");
        }
        for t in ["", "City", "2026", "at 9:41", "Order 551200"] {
            assert_eq!(s.scrub(t), None, "{t}");
        }
        assert!(secret("XK4F-9QPL").scrub("use xk4f 9qpl now").is_some());
        let mut v = json!({ "a": ["482913", { "b": "got 482 913" }], "n": 5, "t": "fine" });
        s.scrub_all(&mut v);
        assert!(!v.to_string().contains("482") && v["t"] == "fine" && v["n"] == 5, "{v}");
    }

    /// A new code doesn't bring the one before it to light.
    #[test]
    fn every_code_stays_hidden_for_its_own_time() {
        let k = Kept::default();
        lock(&k.0).extend([secret("482913"), secret("771204")]);
        let clean = |t: &str| {
            let mut r = Ok(Answer { body: json!(t), images: Vec::new() });
            k.clean(&mut r);
            r.unwrap().body.as_str().unwrap().to_owned()
        };
        let s = clean("first 482913, then 771204");
        assert!(!s.contains("4829") && !s.contains("7712"), "{s}");
        lock(&k.0)[0].until = Instant::now();
        let s = clean("first 482913, then 771204");
        assert!(s.contains("482913") && !s.contains("7712") && k.any(), "{s}");
        lock(&k.0)[0].until = Instant::now();
        assert!(!k.any() && lock(&k.0).is_empty());
    }

    #[test]
    fn it_is_found_in_boxes_side_by_side() {
        let s = secret("471147");
        let f: Frame = Arc::new(Painted { id: 1, at: Instant::now(), size: (128, 64), y: vec![0; 8192], u: vec![0; 2048], v: vec![0; 2048], thumb: (vec![0; 128], 16, 8) });
        let l = |t: &str, x: f32, y: f32| TextLine { text: t.into(), bounds: Rect::new(x, y, 8.0, 8.0), confidence: 1.0, words: Vec::new() };
        let mut v: Vec<_> = "471147".chars().enumerate().map(|(i, c)| l(&c.to_string(), 10.0 + 16.0 * i as f32, 30.0)).collect();
        v.push(l("9", 10.0, 2.0));
        let at = s.places(&v, &f);
        assert!(v[..6].iter().all(|l| at.iter().any(|r| r.contains(l.bounds.center()))) && !at.iter().any(|r| r.contains(v[6].bounds.center())), "{at:?}");
    }

    #[test]
    fn a_painted_picture_has_nothing_left_there() {
        let f: Frame = Arc::new(Painted { id: 7, at: Instant::now(), size: (64, 64), y: (0..4096).map(|i| i as u8).collect(), u: vec![9; 1024], v: vec![9; 1024], thumb: (vec![200; 64], 8, 8) });
        let p = Painted::new(&f, &[Rect::new(10.0, 10.0, 20.0, 10.0), Rect::new(60.0, 60.0, 50.0, 50.0), Rect::new(-9.0, -9.0, 4.0, 4.0)]);
        for y in 10..20 {
            assert!(p.y[y * 64 + 10..y * 64 + 30].iter().all(|v| *v == 90));
        }
        assert_eq!((p.y[9 * 64 + 10], p.u[5 * 32 + 5], p.u[0]), ((9 * 64 + 10) as u8, 128, 9));
        assert_ne!(p.id(), f.id());
        assert_eq!(p.thumb.0[9], 90);
    }
}
