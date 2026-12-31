//! Typing into a field that was named: finding it, proving that it has the focus, emptying it, and reading it back. Not one
//! character leaves while the focus isn't proven. Where the picture is unsure, a single one is the test.

use super::*;
use vision::{Field, FieldFor, Place, right_to_left};

/// Characters between two looks at whether the field is still in front.
const PIECE: usize = 100;
/// Room to the right of a text that a tap needs to land behind it, and how far behind, in points. iOS shows the button that
/// clears a field at the end of it, about 30 points wide.
const ROOM: f32 = 60.0;
const BEHIND: f32 = 20.0;
/// A box this high holds one line, and Return leaves it. In points.
const ONE_LINE: f32 = 72.0;
/// Pictures since the tap that a blinking caret is looked for in.
const KEEP: usize = 6;
/// Longer than a caret stays away while it blinks. A guess.
const BLINK: Duration = Duration::from_millis(1200);
/// An answer to a key or a letter.
const ANSWER: Duration = Duration::from_millis(1500);

/// A field and how to find it again.
#[derive(Clone)]
pub(super) struct Into {
    pub(super) target: Target,
    /// What the agent calls it.
    pub(super) name: String,
    pub(super) field: Field,
    pub(super) size: (u32, u32),
}

/// Typed in this batch, to be read once more when the form is done.
pub(super) struct Filled {
    into: Into,
    want: String,
    sensitive: bool,
}

pub(super) struct Typing<'a> {
    pub(super) text: &'a str,
    pub(super) replace: bool,
    pub(super) sensitive: bool,
    pub(super) submit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Focus {
    /// A caret.
    Proven,
    /// Only the field itself changed: one character has to show the rest.
    Likely,
}

/// What a field shows, against what was typed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Back {
    Same,
    /// The same letters and digits in the app's own form.
    Formed(String),
    /// Only this many characters of it.
    Cut(usize),
    /// A part, in a field that is too narrow for all of it.
    Part,
    /// All of it, and this behind it.
    More(String),
    /// Digits differ here and there, which can be the reader's mistake.
    Digits(String),
    Differs(String, String),
    /// Nothing that can be read, as in a password field.
    Nothing,
}

pub(super) fn not_confirmed(why: impl std::fmt::Display) -> Error {
    Error::new(Code::NotConfirmed, why.to_string())
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Signs that a reader takes for one another.
pub(super) fn alike(c: char) -> char {
    match c {
        'O' | 'o' => '0',
        'l' | 'I' | '|' | 'i' => '1',
        '\u{2018}' | '\u{2019}' | '`' | '\u{b4}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
        '\u{2013}' | '\u{2014}' | '\u{2011}' => '-',
        // their capitals are the same, only larger
        'C' | 'K' | 'P' | 'S' | 'U' | 'V' | 'W' | 'X' | 'Z' => c.to_ascii_lowercase(),
        c => c,
    }
}

/// `narrow`: the text reaches both ends of its field, so there may be more of it.
pub(super) fn compare(want: &str, got: &str, narrow: bool) -> Back {
    let (w, g) = (squash(want), squash(got));
    let g = g.trim_end_matches(['\u{2026}']).trim_end().to_owned();
    if !g.chars().any(char::is_alphanumeric) && w.chars().any(char::is_alphanumeric) {
        return Back::Nothing;
    }
    if w == g {
        return Back::Same;
    }
    let fold = |s: &str| s.chars().map(alike).collect::<String>();
    let (fw, fg) = (fold(&w), fold(&g));
    if fw == fg {
        // an O for a 0 is worth a look; the size of an S isn't
        let digit = w.chars().zip(g.chars()).any(|(a, b)| a != b && (a.is_ascii_digit() || b.is_ascii_digit()));
        let marks = w.chars().zip(g.chars()).any(|(a, b)| a != b && !a.is_alphanumeric());
        return if digit { Back::Digits(g) } else if marks { Back::Formed(g) } else { Back::Same };
    }
    let bare = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let (bw, bg) = (bare(&fw), bare(&fg));
    let any_case = |s: &str| bare(&fold(&s.to_lowercase()));
    if !bw.is_empty() && any_case(&w) == any_case(&g) {
        return Back::Formed(g);
    }
    if fw.contains(&fg) && fg.chars().count() >= 3 && narrow {
        return Back::Part;
    }
    if fw.starts_with(&fg) || !bg.is_empty() && bw.starts_with(&bg) {
        return Back::Cut(bg.chars().count());
    }
    if let Some(more) = fg.strip_prefix(&fw) {
        let n = more.chars().count();
        return Back::More(g.chars().skip(g.chars().count() - n).collect::<String>().trim().to_owned());
    }
    let (a, b): (Vec<char>, Vec<char>) = (bw.chars().collect(), bg.chars().collect());
    if a.len() == b.len() {
        let off: Vec<_> = a.iter().zip(&b).filter(|(a, b)| a != b).collect();
        if off.iter().all(|(a, b)| a.is_ascii_digit() || b.is_ascii_digit()) && off.len() <= 1 + a.len() / 8 {
            return Back::Digits(g);
        }
    }
    match super::text::first_difference(&w, &g) {
        Some((a, b)) => Back::Differs(a, b),
        None => Back::Same,
    }
}

/// What the agent is told of it. An error where a next step would build on something wrong.
pub(super) fn judge(name: &str, back: &Back, sensitive: bool) -> Result<Option<String>> {
    if sensitive {
        return match back {
            Back::Same | Back::Formed(_) | Back::Part => Ok(None),
            Back::Nothing | Back::Digits(_) => Ok(Some(format!("'{name}': typed, but it can't be read back"))),
            Back::Cut(_) | Back::More(_) | Back::Differs(..) => Err(not_confirmed(format!("'{name}' doesn't read back as it was typed. It was not typed again"))),
        };
    }
    let short = |s: &str| if s.chars().count() > 60 { s.chars().take(60).chain(['\u{2026}']).collect() } else { s.to_owned() };
    match back {
        Back::Same => Ok(None),
        Back::Formed(g) => Ok(Some(format!("'{name}' shows it as '{}'", short(g)))),
        Back::Part => Ok(Some(format!("'{name}' is too narrow to show all of it. The part that shows is right"))),
        Back::Digits(g) => Ok(Some(format!("'{name}' reads '{}'. Digits are easily misread: check it in the image or with `zoom`", short(g)))),
        Back::Nothing => Ok(Some(format!("'{name}': typed, but nothing can be read back, as in a password field"))),
        Back::Cut(n) => Err(not_confirmed(format!("'{name}' holds only the first {n} letters and digits of the text. It was not typed again"))),
        Back::More(m) => Err(not_confirmed(format!("'{name}' holds the text and '{}' behind it: a suggestion, or what was there before. It was not typed again", short(m)))),
        Back::Differs(a, b) => Err(not_confirmed(format!("'{name}' reads back differently, first at '{}', which reads '{}'. It was not typed again", short(a), short(b)))),
    }
}

/// At most `most` characters each, never between a letter and what belongs to it.
fn pieces(s: &str, most: usize) -> Vec<String> {
    let joins = |c: char| matches!(c, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0020}'..='\u{e007f}' | '\u{1f1e6}'..='\u{1f1ff}') || c == ' ';
    let mut out = vec![String::new()];
    let (mut n, mut last) = (0, ' ');
    for c in s.chars() {
        if n >= most && !joins(c) && last != '\u{200d}' {
            out.push(String::new());
            n = 0;
        }
        out.last_mut().expect("one at least").push(c);
        (n, last) = (n + 1, c);
    }
    out
}

/// Where a tap puts the caret behind the text `at` in the box `b`. None: there is no room for that.
fn behind(b: &Rect, at: &Rect, right_to_left: bool, pt: f32) -> Option<(f32, f32)> {
    let y = at.center().1;
    if right_to_left {
        (at.x - b.x >= ROOM * pt).then(|| (at.x - BEHIND * pt, y))
    } else {
        (b.right() - at.right() >= ROOM * pt).then(|| (at.right() + BEHIND * pt, y))
    }
}

impl Exec<'_> {
    pub(super) fn pt(&self, size: (u32, u32)) -> f32 {
        vision::point_scale(size.0, size.1)
    }

    /// The field that `t` means, waiting for it to appear.
    pub(super) fn find_field(&mut self, t: &Target, most: Duration) -> Result<Into> {
        if t.image.is_some() {
            return Err(Error::new(Code::BadRequest, "A field is named by its label, or given with `at` or `element`"));
        }
        self.settle()?;
        let name = t.text.clone().unwrap_or_else(|| "the field".into());
        if let Some(s) = self.fixed(t)? {
            let f = self.now()?;
            let lines = self.lines(&f)?;
            let pt = self.pt(s.size);
            // nothing around it that looks like a field: then only a caret in this strip counts
            let strip = Rect::new(0.0, s.p.1 - 30.0 * pt, s.size.0 as f32, 60.0 * pt);
            let field = vision::field_at(&f.planes(), &lines, s.p).unwrap_or(Field { bounds: strip, place: Place::Inside, text: None, faint: false, parts: 1, covered: false, sure: 0.0 });
            return Ok(Into { target: t.clone(), name, field, size: s.size });
        }
        let end = Instant::now() + most;
        let (mut looked, mut miss, mut moved) = (0, None, false);
        loop {
            let f = self.now()?;
            if f.id() != looked {
                looked = f.id();
                match self.field_in(t, &f)? {
                    Ok(field) => return Ok(Into { target: t.clone(), name, field, size: size_of(&f) }),
                    Err(e) => miss = Some(e),
                }
                let label = self.lines(&f)?.iter().find(|l| vision::similarity(&l.text, &name) >= 0.999).map(|l| l.bounds.y);
                if !moved {
                    moved = true;
                    if self.uncover(label, 100.0)? {
                        continue;
                    }
                }
            }
            if Instant::now() >= end {
                return Err(miss.unwrap_or_else(|| Error::new(Code::TargetNotFound, format!("No field at '{name}'"))));
            }
            self.pump(end.saturating_duration_since(Instant::now()))?;
        }
    }

    /// The same in one picture. The inner error is what to say if it stays so.
    pub(super) fn field_in(&mut self, t: &Target, f: &Frame) -> Result<std::result::Result<Field, Error>> {
        let Some(name) = &t.text else { return Ok(Err(Error::new(Code::TargetNotFound, "This field has no label to find it by"))) };
        let lines = self.lines(f)?;
        let at = Instant::now();
        let found = vision::field_for(&f.planes(), &lines, name);
        self.clock.vision += at.elapsed();
        let mut v = match found {
            FieldFor::One(x) => vec![x],
            FieldFor::Several(v) => v,
            FieldFor::None(why) => {
                let closest = match pick::pick(&lines, &self.query(&Target { nth: None, near: None, ..t.clone() }, f)).found {
                    Found::None { closest } => closest,
                    _ => Vec::new(),
                };
                return Ok(Err(Error::new(Code::TargetNotFound, format!("No field at '{name}': {why}. If you see it, give its place with `at`")).closest(closest)));
            }
        };
        if let Some(r) = t.region {
            let area = self.map(f).native_rect(r);
            v.retain(|x| area.contains(x.bounds.center()));
        }
        if let Some(near) = &t.near {
            let by: Vec<_> = lines.iter().filter(|l| vision::similarity(&l.text, near) >= 0.999).map(|l| l.bounds.center()).collect();
            if let [p] = by[..] {
                let far = |x: &Field| (x.bounds.center().1 - p.1).abs();
                v.sort_by(|a, b| far(a).total_cmp(&far(b)));
                v.truncate(1);
            }
        }
        if let Some(n) = t.nth {
            v = v.into_iter().skip(n as usize - 1).take(1).collect();
        }
        let map = self.map(f);
        Ok(match v.len() {
            0 => Err(Error::new(Code::TargetNotFound, format!("No field at '{name}' there"))),
            1 if v[0].covered => Err(Error::new(Code::TargetNotFound, format!("The on-screen keyboard lies over '{name}': scroll it into view first"))),
            1 => Ok(v.remove(0)),
            n => {
                let list = v.iter().map(|x| map.shown(x.bounds)).map(|[x, y, w, h]| format!("{name} at [{}, {}]", x + w / 2.0, y + h / 2.0)).collect();
                Err(Error::new(Code::AmbiguousTarget, format!("{n} fields belong to '{name}': choose with `nth`, `near` or `region`")).closest(list))
            }
        })
    }

    /// The lines of text in the field, without its label.
    fn content(&mut self, into: &Into, f: &Frame) -> Result<Vec<TextLine>> {
        let label = into.target.text.as_deref().filter(|_| matches!(into.field.place, Place::Floating | Place::Inside));
        let lines = self.lines(f)?;
        let own = |l: &&TextLine| into.field.bounds.contains(l.bounds.center()) && label.is_none_or(|n| vision::similarity(&l.text, n) < 0.999);
        Ok(lines.iter().filter(own).cloned().collect())
    }

    /// The pointer goes to the edge, where it covers nothing. In the way it is only a nuisance.
    pub(super) fn step_aside(&mut self) {
        let _ = self.park_known();
    }

    /// Nothing of ours is in the picture: the pointer waits at the edge, and no change is taken for its way any more.
    pub(super) fn clear_view(&mut self) -> Result<()> {
        self.step_aside();
        self.settle()?;
        if let Some(at) = *lock(&self.u.parked) {
            self.path = Path::default();
            self.path.go(at);
            *lock(&self.u.way) = self.path;
        }
        Ok(())
    }

    /// AssistiveTouch's button is moved away if it lies in the row at `y`, up to `below` points under it: it breaks the
    /// outline of a field and hides a switch. Without `y` the label isn't seen, and may lie under it. True when it was moved.
    pub(super) fn uncover(&mut self, y: Option<f32>, below: f32) -> Result<bool> {
        let f = self.now()?;
        let size = size_of(&f);
        let pt = self.pt(size);
        let known = lock(&self.u.button).as_ref().map(|b| b.0).or_else(|| self.kept_button(size));
        // it was cut out over another page, and shows what lies under it: look for it anew. Only one that is known to be there
        // and hangs at a side is taken for it, since it gets dragged
        let known = match known {
            None => None,
            Some(k) => {
                // of the same size and at one of the sides: a column of switches can look like it, and gets dragged for it
                let side = |b: &Rect| (b.x - k.x).abs().min((b.x - (size.0 as f32 - k.right())).abs()) < 5.0 * pt;
                let alike = |b: &Rect| side(b) && (b.w / k.w - 1.0).abs() < 0.15 && (b.h / k.h - 1.0).abs() < 0.15;
                let found = vision::floating(&f.planes()).filter(|b| b.sure >= 0.8 && alike(&b.bounds)).map(|b| b.bounds);
                let clear = match found {
                    Some(b) => vision::switches(&f.planes(), &self.lines(&f)?, None).iter().all(|s| s.bounds.intersect(&b).is_empty()),
                    None => false,
                };
                Some((k, found.filter(|_| clear)))
            }
        };
        let known = known.map(|(k, found)| match found {
            Some(b) => {
                if let Some(look) = vision::Template::cut(&f.planes(), b) {
                    self.u.saw_button(b, look, size);
                }
                b
            }
            None => k,
        });
        let Some(b) = known.filter(|b| y.is_none_or(|y| b.bottom() > y - 20.0 * pt && b.y < y + below * pt)) else { return Ok(false) };
        self.clear_button(Spot { p: b.center(), size })
    }

    /// Taps the field and looks whether it takes the focus.
    fn focus(&mut self, into: &mut Into, p: (f32, f32), most: Duration) -> Result<Focus> {
        self.clear_view()?;
        let before = self.now()?;
        self.basis = Some(Basis::Seen(before.clone()));
        let s = Spot { p, size: into.size };
        self.arrive_at(s)?;
        self.one_tap = true;
        let r = self.press_at(s, false, |h, p| h.tap(p, 1));
        self.one_tap = false;
        r?;
        self.step_aside();
        match self.watch_focus(into, &before, most.max(ANSWER))? {
            Some(f) => Ok(f),
            None => Err(not_confirmed(format!("'{}' was tapped, but nothing shows that it takes text. Nothing was typed", into.name))),
        }
    }

    /// The same by its middle, for a text that proves itself letter by letter.
    pub(super) fn take_focus(&mut self, into: &mut Into) -> Result<Focus> {
        self.focus(into, into.field.bounds.center(), Duration::from_millis(3000))
    }

    /// Whether the field shows the focus, compared with a picture from before. Follows it when the page moves.
    fn watch_focus(&mut self, into: &mut Into, before: &Frame, most: Duration) -> Result<Option<Focus>> {
        // a label of one letter that lights up can look like a caret
        let telling = into.target.text.as_ref().is_none_or(|t| t.chars().filter(|c| c.is_alphanumeric()).count() != 1);
        let (mut seen, mut looked) = (vec![before.clone()], before.id());
        let end = Instant::now() + most;
        let mut last_look = false;
        loop {
            let f = self.now()?;
            if size_of(&f) != into.size {
                return Ok(None);
            }
            if f.id() != looked && (last_look || self.moved.elapsed() >= self.pace.two_frames) {
                looked = f.id();
                let area = into.field.bounds;
                // a text can begin right at the edge of an underlined field
                let pt = self.pt(into.size);
                let wide = Rect { x: area.x - 4.0 * pt, w: area.w + 8.0 * pt, ..area };
                if seen.iter().any(|o| vision::caret(&o.planes(), &f.planes(), &wide).is_some()) {
                    return Ok(Some(if telling { Focus::Proven } else { Focus::Likely }));
                }
                // the page moved to make room: look for the field again, and for its caret in the pictures from here on
                let away = !self.only_here(before, &f, &area) && seen.len() < KEEP;
                if away && into.target.text.is_some()
                    && let Ok(x) = self.field_in(&into.target.clone(), &f)?
                    && x.bounds.iou(&area) < 0.5
                {
                    into.field = x;
                    seen.clear();
                }
                if seen.len() == KEEP {
                    seen.remove(0);
                }
                seen.push(f);
            }
            if last_look {
                break;
            }
            // reading takes time, and the picture of this moment decides
            last_look = Instant::now() >= end;
            self.pump(if last_look { Duration::ZERO } else { self.pace.still })?;
        }
        // the pointer is back where it was in `before`, so no change is its doing
        self.clear_view()?;
        if into.field.sure < 0.6 {
            return Ok(None);
        }
        // a caret that vision can't tell from the text beside it comes and goes
        let end = Instant::now() + BLINK;
        loop {
            let f = self.now()?;
            if self.only_here(before, &f, &into.field.bounds) {
                return Ok(Some(Focus::Likely));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            self.pump(self.pace.still)?;
        }
    }

    /// Something changed in or right around `area`, and nowhere else but where a keyboard came up.
    fn only_here(&self, before: &Frame, f: &Frame, area: &Rect) -> bool {
        self.changed_at(before, f, area, 10.0)
    }

    /// The same for a letter: with it the label may move out of the field to a place above it.
    fn shows_in(&self, before: &Frame, f: &Frame, area: &Rect) -> bool {
        self.changed_at(before, f, area, 40.0)
    }

    fn changed_at(&self, before: &Frame, f: &Frame, area: &Rect, around: f32) -> bool {
        let Some(v) = changes(Thumb::of(&**before), &**f, &self.path) else { return false };
        let pt = self.pt(size_of(f));
        let (near, keys) = (area.grow(10.0 * pt), vision::keyboard(&f.planes()));
        let own = |r: &Rect| near.intersect(r).area() > 0.95 * r.area();
        let close = |r: &Rect| area.grow(around * pt).intersect(r).area() > 0.95 * r.area();
        // the caret that left another field, and a field of this form that changed as it was left
        let left = |r: &Rect| r.w <= 10.0 * pt && r.h <= 44.0 * pt || self.form.iter().any(|x| x.into.field.bounds.grow(10.0 * pt).intersect(r).area() > 0.95 * r.area());
        v.iter().any(own) && v.iter().all(|r| close(r) || left(r) || keys.is_some_and(|k| k.grow(10.0 * pt).intersect(r).area() > 0.95 * r.area()))
    }

    /// A question or sheet that lies in front now and wasn't there in `before`.
    pub(super) fn came_up(&mut self, before: Option<&Frame>) -> Result<Option<vision::Popup>> {
        let f = self.now()?;
        let lines = self.lines(&f)?;
        let old = before.filter(|b| size_of(b) == size_of(&f));
        let Some(p) = vision::popup(&f.planes(), &lines, old.map(|b| b.planes()).as_ref()) else { return Ok(None) };
        if let Some(b) = old
            && let Some(had) = vision::popup(&b.planes(), &self.lines(b)?, None)
            && had.bounds.iou(&p.bounds) > 0.8
            && had.text == p.text
        {
            return Ok(None);
        }
        Ok(Some(p))
    }

    /// Everything in the field is marked, so that the next letter takes its place. Nothing is typed.
    fn mark_all(&mut self, into: &Into, text: Option<&Rect>) -> Result<()> {
        self.settle()?;
        let (host, udid) = (self.u.host.clone(), self.u.udid.clone());
        let known = host.swapped(&udid).is_some();
        let pt = self.pt(into.size);
        let near = into.field.bounds.grow(8.0 * pt);
        for other in [false, true] {
            if other && known {
                break;
            }
            let before = self.now()?;
            if other {
                // which of Ctrl and Cmd this phone has where isn't known yet
                let (host, udid) = (host.clone(), udid.clone());
                self.input(false, move |_| host.key_as(&udid, "cmd+a", true))?;
            } else {
                self.input(false, |h| h.key("cmd+a"))?;
            }
            self.settle()?;
            let after = self.now()?;
            if let Some(r) = vision::marked(&before.planes(), &after.planes(), &into.field.bounds) {
                if near.intersect(&r).area() < 0.95 * r.area() {
                    self.input(false, |h| h.key("right"))?;
                    return Err(not_confirmed(format!("Marking everything reached beyond '{}', so nothing was typed", into.name)));
                }
                return Ok(());
            }
            // a mark without colour, but as wide as the text
            let wide = text.is_some_and(|t| {
                let v = changes(Thumb::of(&*before), &*after, &self.path).unwrap_or_default();
                !v.is_empty() && v.iter().all(|r| near.intersect(r).area() > 0.95 * r.area()) && v.iter().fold(Rect::default(), |a, b| a.union(b)).w > (0.7 * t.w).max(30.0 * pt)
            });
            if wide {
                return Ok(());
            }
        }
        if text.is_some() {
            return Err(not_confirmed(format!("The text in '{}' could not be marked, so nothing was typed", into.name)));
        }
        Ok(())
    }

    pub(super) fn type_into(&mut self, t: &Target, w: &Typing, most: Duration) -> Result<()> {
        let text = w.text.replace("\r\n", "\n").replace('\r', "\n");
        // all of it, before anything is tapped
        let bad: String = text.chars().filter(|c| !(' '..='~').contains(c) && *c != '\n').fold(String::new(), |s, c| if s.contains(c) { s } else { s + &c.to_string() });
        if bad.contains('\t') {
            return Err(Error::new(Code::BadRequest, "A tab leaves the field, so nothing was typed"));
        }
        if !bad.is_empty() {
            let which = if w.sensitive { "it can't type".to_owned() } else { format!("no key types: {bad}") };
            return Err(Error::new(Code::UntypableText, format!("The text has characters that {which}. Nothing was typed")));
        }
        self.not_locked()?;
        let mut into = self.find_field(t, most)?;
        let pt = self.pt(into.size);
        if text.contains('\n') && into.field.bounds.h < ONE_LINE * pt {
            return Err(Error::new(Code::BadRequest, format!("'{}' looks like a field of one line, where a line break sends or leaves it. Nothing was typed", into.name)));
        }
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if self.ask_for_row(&Left::typed(&lines, w.submit, w.sensitive, Some(&into.name)))? {
            // the user took their time
            into = self.find_field(t, most)?;
        }
        let f = self.now()?;
        self.typed_on = self.may_type(&f, w.submit || text.contains('\n'))?;
        let had = self.content(&into, &f)?;
        let had: Vec<TextLine> = if into.field.faint { Vec::new() } else { had };
        let last = had.iter().max_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
        let p = match last {
            Some(l) if !w.replace && into.field.parts == 1 => {
                let rtl = right_to_left([l.text.as_str()]).unwrap_or(false);
                behind(&into.field.bounds, &l.bounds, rtl, pt).ok_or_else(|| Error::new(Code::BadRequest, format!("'{}' is full of text already, and there is no place behind it to tap. `replace: true` puts yours in its place", into.name)))?
            }
            _ => into.field.bounds.center(),
        };
        let had_box = had.iter().map(|l| l.bounds).reduce(|a, b| a.union(&b));
        let had_text = squash(&had.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "));
        let focus = self.focus(&mut into, p, most)?;
        self.clear_view()?;
        let mut rest = text.as_str();
        if focus == Focus::Likely && !text.is_empty() {
            let first: String = pieces(&text, 1).swap_remove(0);
            if first.starts_with('\n') {
                return Err(not_confirmed(format!("Only a caret could show that '{}' takes text, and none was seen. Nothing was typed", into.name)));
            }
            self.one_letter(&into, &first)?;
            if !w.replace {
                rest = &rest[first.len()..];
            }
        }
        if w.replace {
            self.mark_all(&into, had_box.as_ref())?;
            // what stood there is gone with the next letter
            *lock(&self.u.wrote) = None;
            if text.is_empty() {
                self.input(false, |h| h.key("backspace"))?;
                self.settle()?;
                let f = self.now()?;
                let left = self.content(&into, &f)?;
                // a prompt may show again in its place
                let same = had_box.is_some() && squash(&left.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")) == had_text;
                return if same { Err(not_confirmed(format!("'{}' still shows its old text", into.name))) } else { Ok(()) };
            }
        }
        self.write(&mut into, rest, text.chars().count() - rest.chars().count(), (w.submit, w.sensitive))?;
        let want = if w.replace || had_text.is_empty() { text.clone() } else { format!("{had_text}{text}") };
        self.read_again(&mut into, &want, w.sensitive)?;
        self.form.retain(|x| x.into.target != into.target);
        self.form.push(Filled { into, want, sensitive: w.sensitive });
        if w.submit {
            let known = self.now()?;
            // those before it have been left by now
            self.check_form(1)?;
            self.return_then("", false, w.sensitive, Some(&known))?;
        }
        Ok(())
    }

    /// The test of a focus that no caret proves.
    fn one_letter(&mut self, into: &Into, c: &str) -> Result<()> {
        self.settle()?;
        let before = self.now()?;
        let c = c.to_owned();
        self.input(false, move |h| h.text(&c))?;
        self.cause = Cause::Text;
        let end = Instant::now() + ANSWER;
        let mut last_look = false;
        loop {
            let f = self.now()?;
            if self.shows_in(&before, &f, &into.field.bounds) {
                return Ok(());
            }
            if !last_look && Instant::now() >= end {
                last_look = true;
                continue;
            }
            if last_look {
                return Err(not_confirmed(format!("One character was sent, and it did not show up in '{}'. Nothing more was typed: look where it went", into.name)));
            }
            self.pump(end.saturating_duration_since(Instant::now()))?;
        }
    }

    /// The text in pieces, each only while nothing lies over the field. `sent`: characters that went out before.
    fn write(&mut self, into: &mut Into, text: &str, mut sent: usize, (submit, secret): (bool, bool)) -> Result<()> {
        let all = sent + text.chars().count();
        let stopped = |n: usize, why: &str| Error::new(Code::Interrupted, format!("{why}, after {n} of {all} characters. Nothing more was typed"));
        let first = self.now()?;
        let lines: Vec<&str> = text.split('\n').collect();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                let left: Vec<String> = lines[i..].iter().map(|l| (*l).to_owned()).collect();
                self.row_goes_on(&left, submit, secret)?;
            }
            // line by line, as each Return may send its own
            self.note_typed(line, secret);
            for (j, piece) in pieces(line, PIECE).into_iter().filter(|p| !p.is_empty()).enumerate() {
                if j > 0 {
                    self.settle()?;
                    if let Some(p) = self.came_up(Some(&first))? {
                        return Err(stopped(sent, &format!("A question came up: \"{}\"", super::answer::shown(&p.text))));
                    }
                    let f = self.now()?;
                    if size_of(&f) != into.size || share(&first, &f) > 0.5 {
                        return Err(stopped(sent, "The screen changed"));
                    }
                }
                self.app_still_shows()?;
                let n = piece.chars().count();
                self.type_out(&piece, (sent, all)).map_err(|e| if stalled::is_midway(&e) { e } else { Error { detail: format!("{} This was after {sent} of {all} characters", e.detail), retryable: false, ..e } })?;
                self.cause = Cause::Text;
                sent += n;
            }
            if i + 1 < lines.len() {
                self.settle()?;
                let before = self.now()?;
                self.return_then(&super::text::rest_of(text, i + 1), submit, secret, Some(&first))?;
                self.settle()?;
                sent += 1;
                let f = self.now()?;
                let there = self.content(into, &f)?.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
                // its beginning is enough: a reader may slip further on
                let fold = |s: &str| squash(s).chars().map(alike).collect::<String>();
                let begins: String = fold(line).chars().take(12).collect();
                if !fold(&there).contains(&begins) {
                    return Err(not_confirmed(format!("After a line break the text is no longer in '{}': it may have been sent. Nothing more was typed, after {sent} of {all} characters", into.name)));
                }
                if self.watch_focus(into, &before, ANSWER)?.is_none() {
                    return Err(stopped(sent, &format!("After a line break nothing shows that '{}' still takes text", into.name)));
                }
            }
        }
        if submit { Ok(()) } else { self.last_line() }
    }

    /// Reads the field once the screen is at rest, and says what the agent has to know.
    fn read_again(&mut self, into: &mut Into, want: &str, sensitive: bool) -> Result<()> {
        self.settle()?;
        let f = self.now()?;
        if let Some(p) = self.came_up(self.typed_on.clone().as_ref())? {
            return Err(Error::new(Code::Interrupted, format!("Typed into '{}', but a question lies over it: \"{}\"", into.name, super::answer::shown(&p.text))));
        }
        let back = self.shows_of(into, want, &f)?;
        if matches!(back, Back::Differs(..)) && lost_capitals(want, &self.text_of(into, &f)?) {
            return self.renew_keys();
        }
        self.notes.extend(judge(&into.name, &back, sensitive)?);
        Ok(())
    }

    fn text_of(&mut self, into: &Into, f: &Frame) -> Result<String> {
        Ok(self.content(into, f)?.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "))
    }

    /// The field as it is now, against what was typed.
    fn shows_of(&mut self, into: &mut Into, want: &str, f: &Frame) -> Result<Back> {
        // the label may have moved up, and the page with it. A prompt is gone now, and its field is where it was
        if into.target.text.is_some()
            && let Ok(x) = self.field_in(&into.target.clone(), f)?
            && x.parts == into.field.parts
        {
            into.field = x;
        }
        if into.field.parts > 1 {
            let b = into.field.bounds;
            into.field.bounds = Rect { w: b.w * into.field.parts as f32 * 1.5, ..b }.intersect(&Rect::new(0.0, 0.0, into.size.0 as f32, into.size.1 as f32));
        }
        let lines = self.content(into, f)?;
        let all = lines.iter().map(|l| l.bounds).fold(Rect::default(), |a, b| a.union(&b));
        let got = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        Ok(compare(want, &got, all.w > 0.8 * into.field.bounds.w))
    }

    /// Reads the fields filled so far once more, but for the last `but`: iOS corrects and apps reshape a text when its
    /// field is left. An error where one no longer holds what was typed.
    pub(super) fn check_form(&mut self, but: usize) -> Result<()> {
        if self.form.len() <= but {
            return Ok(());
        }
        let last = self.form.split_off(self.form.len() - but);
        let all = std::mem::replace(&mut self.form, last);
        self.settle()?;
        let f = self.now()?;
        for mut x in all {
            if size_of(&f) != x.into.size || x.into.target.text.is_none() {
                continue;
            }
            // one that has scrolled away can't be read, and was right when it was typed
            if self.field_in(&x.into.target.clone(), &f)?.is_err() {
                continue;
            }
            let back = self.shows_of(&mut x.into, &x.want, &f)?;
            if let Err(e) = judge(&x.into.name, &back, x.sensitive) {
                return Err(Error { detail: format!("Read once more after it was left: {}", e.detail), ..e });
            }
        }
        Ok(())
    }
}

impl Exec<'_> {
    /// Before a step that isn't typing: the form is done.
    pub(super) fn form_done(&mut self) -> Result<()> {
        // the last one was read a moment ago, and still has the focus
        let r = self.check_form(1);
        self.form.clear();
        r.map_err(|e| Error { detail: format!("{}. This step was not done", e.detail), ..e })
    }

    /// At the end of the batch, where no step is left to stop.
    pub(super) fn form_ends(&mut self) -> Result<()> {
        match self.check_form(1) {
            Err(e) if e.code == Code::NotConfirmed => self.notes.push(e.detail),
            r => r?,
        }
        self.form.clear();
        Ok(())
    }
}

fn lost_capitals(want: &str, got: &str) -> bool {
    let n = want.chars().filter(|c| c.is_ascii_uppercase() && !"CIKOPSUVWXZ".contains(*c)).count();
    n > 0 && squash(want) != squash(got) && squash(want).to_lowercase() == squash(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_reads_as_typed_or_the_difference_has_a_name() {
        use Back::*;
        for (want, got, narrow, back) in [
            ("Rome", "Rome", false, Same),
            ("New  York", "New York", false, Same),
            // the size of a letter, but not a digit for a letter
            ("Salz", "salz", false, Same),
            ("5550101234", "555-010-1234", false, Formed("555-010-1234".into())),
            ("5550101234", "(555) 010-1234", false, Formed("(555) 010-1234".into())),
            ("berlin", "BERLIN", false, Formed("BERLIN".into())),
            ("it's", "it\u{2019}s", false, Formed("it\u{2019}s".into())),
            ("abcdefghijklmn", "abcdefghij", false, Cut(10)),
            ("a long text that goes on", "text that goes on", true, Part),
            ("a long text that goes on", "a long text\u{2026}", true, Part),
            ("Rom", "Rome wasn't built", false, More("e wasn't built".into())),
            ("Rome", "ParisRome", false, Differs("Rome".into(), "ParisRome".into())),
            ("teh cat", "the cat", false, Differs("teh".into(), "the".into())),
            ("Order 482913", "Order 482973", false, Digits("Order 482973".into())),
            ("B0B", "BOB", false, Digits("BOB".into())),
            ("Order 482913", "Order 911", false, Differs("482913".into(), "911".into())),
            ("secret", "\u{2022}\u{2022}\u{2022}\u{2022}", false, Nothing),
            ("secret", "", false, Nothing),
        ] {
            assert_eq!(compare(want, got, narrow), back, "{want} {got}");
        }
    }

    #[test]
    fn what_is_wrong_stops_and_a_secret_is_never_quoted() {
        for (b, ok) in [(Back::Same, true), (Back::Formed("x".into()), true), (Back::Part, true), (Back::Nothing, true), (Back::Digits("1".into()), true), (Back::Cut(3), false), (Back::More("hunter2".into()), false), (Back::Differs("hunter2".into(), "hunter3".into()), false)] {
            assert_eq!(judge("City", &b, false).is_ok(), ok, "{b:?}");
            let said = match judge("City", &b, true) {
                Ok(s) => s.unwrap_or_default(),
                Err(e) => {
                    assert!(e.code == Code::NotConfirmed && !e.retryable);
                    e.detail
                }
            };
            assert!(!said.contains("hunter"), "{said}");
        }
    }

    #[test]
    fn pieces_keep_what_belongs_together() {
        for s in ["", "abc", "a\u{301}b\u{308}c", "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} x", "\u{1f44d}\u{1f3fd}\u{1f44d}", "one two three"] {
            for n in 1..4 {
                let v = pieces(s, n);
                assert_eq!(v.concat(), s);
                assert!(v.iter().skip(1).all(|p| !p.starts_with(['\u{301}', '\u{308}', '\u{200d}', '\u{1f3fd}', ' '])), "{v:?}");
            }
        }
        assert_eq!(pieces(&"x".repeat(250), 100).iter().map(String::len).collect::<Vec<_>>(), [100, 100, 50]);
    }

    #[test]
    fn the_caret_goes_behind_a_text_only_where_there_is_room() {
        let b = Rect::new(0.0, 0.0, 300.0, 44.0);
        assert_eq!(behind(&b, &Rect::new(10.0, 10.0, 100.0, 20.0), false, 1.0), Some((130.0, 20.0)));
        assert_eq!(behind(&b, &Rect::new(190.0, 10.0, 100.0, 20.0), true, 1.0), Some((170.0, 20.0)));
        // the button that clears the field would be hit
        assert_eq!(behind(&b, &Rect::new(10.0, 10.0, 240.0, 20.0), false, 1.0), None);
    }
}
