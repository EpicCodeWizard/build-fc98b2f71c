//! Notices that an input is about to reach other people, cost money or do what can't be undone, and asks the user first.
//! Every input of a batch comes through [`Exec::gate`], and the hands take no press that didn't.
//!
//! It goes by what the screen shows at the moment of the press: the words on the control, where it stands, and what the agent
//! says about it. That is a net, no proof. What it can't see is listed in docs/approval.md.

use std::sync::OnceLock;

use proto::approve::Act;

use super::answer::consents;
use super::*;
use crate::approval::{Deed, Near, Waiting};
use crate::pass::Kind;

/// So far around its words a control counts as pressed, in points. This is only for asking: iOS takes nothing beside a button's edge
/// (measured, 2 to 14 points), but where the edge is isn't known here.
const AROUND: f32 = 14.0;
/// Between the middle of a wide button and where it was pressed.
const WIDE: f32 = 165.0;
/// Words that may follow in "pay with card".
const MORE: usize = 3;
/// What a question quotes of a page at most.
const PAGE: usize = 400;

/// What an input does, as far as whoever sends it knows.
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Touch {
    /// Nothing that a control would take: the pointer on its way, letters, a scroll, Home.
    #[default]
    None,
    /// A finger comes down there.
    At(Spot),
    /// Return, alone or with other keys.
    Return,
    /// Mail's keys for sending.
    Mails,
    /// A finger from here on sideways or up and down.
    Drag(Spot),
    /// Over the end of a row, which carries out what lies behind it.
    RowEnd(Spot),
    /// A finger that was put down earlier lifts here.
    Lift,
    /// The row of an app that was looked up in the list of installed ones.
    App,
}

impl From<Touch> for Kind {
    fn from(t: Touch) -> Kind {
        match t {
            Touch::At(_) | Touch::App => Kind::Finger,
            Touch::Return | Touch::Mails => Kind::Return,
            _ => Kind::Rest,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    Is(Act),
    /// Only where money shows or something was typed.
    Perhaps(Act),
    Slide,
    No,
}

struct Words {
    whole: HashMap<&'static str, Word>,
    begins: Vec<(&'static str, Word)>,
}

fn words() -> &'static Words {
    static ALL: OnceLock<Words> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut w = Words { whole: HashMap::new(), begins: Vec::new() };
        for (kind, list) in include_str!("outward.txt").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(": ")) {
            let kind = match kind {
                "send" => Word::Is(Act::Send),
                "call" => Word::Is(Act::Call),
                "buy" => Word::Is(Act::Buy),
                "book" => Word::Is(Act::Book),
                "delete" => Word::Is(Act::Delete),
                "allow" => Word::Is(Act::Allow),
                "?send" => Word::Perhaps(Act::Send),
                "?buy" => Word::Perhaps(Act::Buy),
                "slide" => Word::Slide,
                _ => Word::No,
            };
            for one in list.split('|').map(str::trim) {
                match one.strip_suffix('*') {
                    Some(b) => w.begins.push((b, kind)),
                    // a word that is there twice keeps its surer meaning, which comes first
                    None => drop(w.whole.entry(one).or_insert(kind)),
                }
            }
        }
        w
    })
}

/// Lower case, straight quotes, no signs around it: an arrow or a lock often stands beside the word.
fn fold(s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).map(|c| if c == '\u{2019}' { '\'' } else { c }).collect();
    let s = s.to_lowercase();
    let s = s.trim_matches(|c: char| !c.is_alphanumeric());
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn wide_script(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af))
}

/// What a label means that stands alone on its control.
fn meaning(label: &str) -> Option<Word> {
    let l = fold(label);
    if l.is_empty() {
        return None;
    }
    let w = words();
    if let Some(k) = w.whole.get(&*l) {
        return Some(*k).filter(|k| *k != Word::No);
    }
    const AND: [&str; 17] = ["&", "and", "or", "of", "und", "oder", "et", "ou", "y", "o", "e", "en", "of", "och", "og", "i", "и"];
    let hit = w.begins.iter().filter(|(b, _)| {
        let Some(rest) = l.strip_prefix(b) else { return false };
        if rest.is_empty() {
            return true;
        }
        if wide_script(b) {
            return rest.chars().count() <= 8;
        }
        // another word begins with it, such as "payments"
        if rest.starts_with(|c: char| c.is_alphanumeric()) {
            return false;
        }
        let v: Vec<_> = rest.split_whitespace().collect();
        v.len() <= MORE && !v.first().is_some_and(|f| AND.contains(f))
    });
    if let Some((_, k)) = hit.max_by_key(|(b, _)| b.len()) {
        return Some(*k);
    }
    // "pay and display": it begins with such a word, and goes on as something else
    let goes_on = w.begins.iter().any(|(b, _)| l.strip_prefix(b).is_some_and(|r| r.starts_with(' ') && r.split_whitespace().next().is_some_and(|f| AND.contains(&f))));
    (!goes_on && consents(label)).then_some(Word::Is(Act::Allow))
}

/// An amount with its currency.
fn money(s: &str) -> bool {
    const SIGNS: [char; 12] = ['$', '€', '£', '¥', '₹', '₩', '₽', '₺', '₴', '₪', '฿', '￥'];
    const NAMES: [&str; 15] = ["eur", "usd", "gbp", "chf", "sek", "nok", "dkk", "pln", "czk", "jpy", "inr", "kr", "zł", "tl", "円"];
    let digit = s.chars().any(|c| c.is_ascii_digit());
    digit && (s.contains(SIGNS) || s.to_lowercase().split(|c: char| !c.is_alphabetic()).any(|w| NAMES.contains(&w)))
}

/// One label. The reader takes two buttons in a row for one line.
#[derive(Clone, Debug, PartialEq)]
struct Label {
    text: String,
    at: Rect,
}

fn labels(lines: &[TextLine]) -> Vec<Label> {
    let mut v = Vec::new();
    for l in lines {
        if l.words.len() < 2 {
            v.push(Label { text: l.text.clone(), at: l.bounds });
            continue;
        }
        let mut one: Option<Label> = None;
        for w in &l.words {
            match &mut one {
                Some(o) if w.bounds.x - o.at.right() <= 1.1 * l.bounds.h && o.at.x <= w.bounds.x => {
                    o.text = format!("{} {}", o.text, w.text);
                    o.at = o.at.union(&w.bounds);
                }
                _ => v.extend(one.replace(Label { text: w.text.clone(), at: w.bounds })),
            }
        }
        v.extend(one);
    }
    v
}

/// The labels a finger at `p` would press, the likeliest first.
fn under(all: &[Label], p: (f32, f32), size: (f32, f32), pt: f32) -> Vec<Label> {
    let far = |l: &Label| {
        let dx = (l.at.x - p.0).max(p.0 - l.at.right()).max(0.0);
        let dy = (l.at.y - p.1).max(p.1 - l.at.bottom()).max(0.0);
        dx.hypot(dy)
    };
    let mut v: Vec<&Label> = all.iter().filter(|l| l.at.grow(AROUND * pt).contains(p)).collect();
    v.sort_by(|a, b| far(a).total_cmp(&far(b)));
    // on a wide button the words are in the middle, and one can press anywhere
    let row = |l: &&Label| (l.at.center().1 - p.1).abs() <= 22.0 * pt;
    let middle = |l: &&Label| (l.at.center().0 - size.0 / 2.0).abs() < 14.0 * pt;
    if v.is_empty() {
        let in_row: Vec<&Label> = all.iter().filter(row).collect();
        if let [l] = in_row[..]
            && middle(&l)
            && (l.at.center().0 - p.0).abs() <= WIDE * pt
        {
            v.push(l);
        }
    }
    // a second line of the same button, such as its price
    if let Some(first) = v.first().copied().filter(middle) {
        let next = |l: &&Label| *l != first && middle(l) && (l.at.center().1 - first.at.center().1).abs() < 24.0 * pt;
        v.extend(all.iter().filter(next));
    }
    v.dedup();
    v.into_iter().cloned().collect()
}

/// Lines such as "To: Ann", which a message has at its top.
fn addressed(all: &[Label]) -> Option<(String, Rect)> {
    const TO: [&str; 14] = ["to", "an", "à", "para", "a", "aan", "till", "til", "do", "кому", "宛先", "收件人", "받는 사람", "إلى"];
    all.iter().find_map(|l| {
        let (head, rest) = l.text.split_once([':', '：'])?;
        TO.contains(&&*fold(head)).then(|| (rest.trim().to_owned(), l.at))
    })
}

/// What the picture says about an input.
#[derive(Clone, Debug, PartialEq)]
struct Hit {
    act: Act,
    what: String,
    /// The field whose text goes out.
    text: Option<String>,
}

/// A cross, as beside a search field, sends nothing: ink along both diagonals and none between them.
fn is_cross(f: &Frame, p: (f32, f32), pt: f32) -> bool {
    let planes = f.planes();
    let at = |x: f32, y: f32| {
        let (x, y) = (x.round() as i64, y.round() as i64);
        let inside = x >= 0 && y >= 0 && x < planes.width as i64 && y < planes.height as i64;
        inside.then(|| planes.y[y as usize * planes.stride_y as usize + x as usize] as i32)
    };
    // the finger may be off its middle by a little
    for r in [4.0f32, 5.0, 6.0, 7.0] {
        for dx in -3..=3 {
            for dy in -3..=3 {
                let c = (p.0 + dx as f32 * 1.5 * pt, p.1 + dy as f32 * 1.5 * pt);
                let r = r * pt;
                let Some(ink) = at(c.0, c.1) else { continue };
                let arm = |x: f32, y: f32| [0.45f32, 0.75].iter().all(|k| at(c.0 + x * r * k, c.1 + y * r * k).is_some_and(|v| (v - ink).abs() < 40));
                let gap = |x: f32, y: f32| at(c.0 + x * r, c.1 + y * r).is_some_and(|v| (v - ink).abs() > 70);
                let (d, a) = ([(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)], [(0.8, 0.0), (-0.8, 0.0), (0.0, 0.8), (0.0, -0.8)]);
                if d.iter().all(|(x, y)| arm(*x, *y)) && a.iter().all(|(x, y)| gap(*x, *y)) {
                    return true;
                }
            }
        }
    }
    false
}

/// The address of a page and nothing else, as in a browser's field.
fn is_address(s: &str) -> bool {
    let s = s.trim();
    !s.contains(char::is_whitespace) && s.rsplit_once('.').is_some_and(|(a, b)| !a.is_empty() && b.chars().take_while(|c| c.is_ascii_alphabetic()).count() >= 2)
}

/// The field at the lower end of a screen in which a message is written. Its text, None while only a prompt is in it.
fn composer(f: &Frame, lines: &[TextLine], all: &[Label], p: (f32, f32), pt: f32) -> Option<(Rect, Option<String>)> {
    let planes = f.planes();
    let (w, h) = (planes.width as f32, planes.height as f32);
    // inside the field, or a finger's width from its end on either side
    let near = [0.0, -48.0, -80.0, 48.0, 80.0].map(|d| (p.0 + d * pt, p.1));
    let field = near.iter().filter(|q| q.0 > 0.0 && q.0 < w).find_map(|q| vision::field_at(&planes, lines, *q))?;
    let b = field.bounds;
    if b.w < 0.35 * w || b.center().1 < 0.35 * h {
        return None;
    }
    // under it only the keyboard, and the bar at the bottom
    let keys = vision::keyboard(&planes).map_or(h, |k| k.y);
    let under = all.iter().filter(|l| l.at.y > b.bottom() + 12.0 * pt && l.at.y < keys).count();
    if under > 0 {
        return None;
    }
    Some((b, field.text.filter(|_| !field.faint)))
}

impl Exec<'_> {
    /// Asks the user before an input that they have to know of, and returns once they said yes to exactly that.
    pub(super) fn gate(&mut self, t: Touch) -> Result<()> {
        let wish = self.wish_for(t);
        if matches!(t, Touch::None | Touch::App) && wish.is_none() {
            return Ok(());
        }
        let Some(deed) = self.deed(t, wish.as_ref())? else { return Ok(()) };
        if let Some(j) = &mut self.judged {
            j.deed = Some(deed.clone());
        }
        if matches!(t, Touch::Lift) || self.holding && matches!(t, Touch::None) {
            return Err(Error::new(Code::NotPermitted, format!("{} needs the user's yes, and no finger can wait for that. Nothing was pressed there: use `tap`", deed.what)));
        }
        let (core, ask, phone) = (self.core, self.ask, self.u.called());
        if core.approvals.covers(ask.client.id, &self.u.udid, self.u.locks.load(SeqCst), &deed) {
            if deed.act == Act::Send {
                self.wrote = None;
                self.u.wrote.store(false, Relaxed);
            }
            if wish.is_some() {
                self.wish = None;
            }
            self.u.may_look()?;
            return self.check();
        }
        debug::note("approval", json!({ "act": deed.act }));
        let deed_sends = deed.act == Act::Send;
        let hands_off = std::mem::replace(&mut self.hands_off, true);
        let before = Instant::now();
        let r = core.needs_yes(ask, &self.u.udid, &phone, deed, &mut Screen { x: self, t, wish: wish.clone() });
        self.hands_off = hands_off;
        self.clock.wait += before.elapsed();
        self.note_refusal(&r);
        r?;
        if wish.is_some() {
            self.wish = None;
        }
        if deed_sends {
            // it is on its way now, and the next text is another one
            self.wrote = None;
            self.u.wrote.store(false, Relaxed);
        }
        // the user may have locked it with the same hand
        self.u.may_look()?;
        self.check()
    }

    /// For a step with a way of its own, before anything of it: its inputs come one after the other with looks between them, and
    /// none of them says what the step is about.
    pub(super) fn ask_for_step(&mut self) -> Result<()> {
        if self.wish.is_none() || self.wish_at != plan::Asks::First {
            return Ok(());
        }
        self.look_first()?;
        self.gate(Touch::None)
    }

    /// What the agent wants the user asked about, if this input is the one to ask at.
    fn wish_for(&self, t: Touch) -> Option<String> {
        let now = match self.wish_at {
            plan::Asks::First | plan::Asks::Press => true,
            plan::Asks::Return => matches!(t, Touch::Return | Touch::Mails),
            plan::Asks::Own => false,
        };
        self.wish.clone().filter(|_| now)
    }

    /// Ends the step: from now on [`Exec::check`] fails with it, so no other way is tried.
    fn note_refusal(&mut self, r: &Result<()>) {
        if let Err(e) = r
            && matches!(e.code, Code::NeedsApproval | Code::Declined)
        {
            self.refused = Some(e.clone());
        }
    }

    /// Keeps what was typed, to show it whole should it be sent. Secrets are only counted.
    pub(super) fn note_typed(&mut self, text: &str, secret: bool) {
        self.u.wrote.store(true, Relaxed);
        let text = if secret { format!("[{} characters that are kept secret]", text.chars().count()) } else { text.to_owned() };
        self.wrote = Some(Wrote { text, secret });
    }

    fn wrote_here(&self) -> bool {
        self.wrote.is_some() || self.u.wrote.load(Relaxed)
    }

    /// The same for something that is no press on this screen, such as a link. The phone has to stay as it is meanwhile.
    pub(super) fn ask_about(&mut self, act: Act, what: String) -> Result<()> {
        let mut deed = Deed::new(act, what);
        deed.reason = self.wish.take();
        self.ask_fixed(deed)
    }

    fn ask_fixed(&mut self, deed: Deed) -> Result<()> {
        let (core, ask, phone) = (self.core, self.ask, self.u.called());
        let hands_off = std::mem::replace(&mut self.hands_off, true);
        let d = deed.clone();
        let r = core.needs_yes(ask, &self.u.udid, &phone, deed, &mut Fixed { x: self, deed: d });
        self.hands_off = hands_off;
        self.note_refusal(&r);
        r?;
        self.u.may_look()?;
        self.check()
    }

    /// One question for all that the task names.
    pub(super) fn ask_for_task(&mut self) -> Result<()> {
        let v = std::mem::take(&mut self.wishes);
        let deed = crate::task::question(&v, self.wish.take())?;
        self.ask_fixed(deed)?;
        self.core.approvals.grant(crate::task::Task::new(self.ask.client.id, &self.u.udid, self.u.locks.load(SeqCst), v));
        self.notes.push("The user said yes. It covers exactly these, for 10 minutes; anything else is asked about by itself".into());
        Ok(())
    }

    /// While the user thinks: whatever ends it, and else the phone stays awake.
    fn thinks(&mut self) -> Result<()> {
        self.check()?;
        self.may_go_on()?;
        self.u.may_look()?;
        if !self.holding {
            self.u.stay_awake(&|| self.core.barred(self.ask.client.id, self.u));
        }
        Ok(())
    }

    /// What the running step would do with this input now. None: nothing the user has to be asked about.
    fn deed(&mut self, t: Touch, wish: Option<&String>) -> Result<Option<Deed>> {
        let f = self.now()?;
        // nothing of the user's other apps is read
        let closed = self.u.switcher.load(SeqCst);
        let lines = if closed { Arc::default() } else { self.lines(&f)? };
        let all = labels(&lines);
        let (size, pt) = ((size_of(&f).0 as f32, size_of(&f).1 as f32), vision::point_scale(size_of(&f).0, size_of(&f).1));
        let hit = self.hit(t, &f, &lines, &all, size, pt)?;
        let own = matches!(t, Touch::None | Touch::App).then(|| self.doing.1.clone()).flatten();
        let Some(hit) = hit.or_else(|| wish.map(|_| Hit { act: Act::Other, what: self.names(t, &all, size, pt), text: own })) else { return Ok(None) };
        let what = match hit.what.strip_prefix("Tap ") {
            Some(rest) if matches!(t, Touch::At(_)) => format!("{} {rest}", self.finger),
            _ => hit.what,
        };
        let mut d = Deed::new(hit.act, what);
        d.to = addressed(&all).map(|a| a.0).filter(|t| !t.is_empty()).or_else(|| heading(&lines, &f));
        d.app = self.u.front.known().or_else(|| lock(&self.u.app).clone());
        d.reason = wish.cloned();
        d.near = Some(Near {
            apps: self.u.front.known().into_iter().chain(lock(&self.u.app).clone()).collect(),
            page: lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "),
            typed: self.wrote.as_ref().filter(|w| !w.secret).map(|w| w.text.clone()),
        });
        d.text = match hit.text {
            Some(t) => Some(self.whole(t)),
            None if closed => None,
            None => self.quote(&f, &lines, size, pt)?,
        };
        Ok(Some(d))
    }

    /// Of a long text the field shows only a part. What was typed is told whole, if that part is of it.
    fn whole(&self, seen: String) -> String {
        let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        match &self.wrote {
            Some(w) if w.secret => w.text.clone(),
            Some(w) if squash(&w.text).contains(&squash(&seen)) && squash(&w.text).len() > squash(&seen).len() => w.text.clone(),
            _ => seen,
        }
    }

    /// What a question or a page says, for a button that isn't about one text field.
    fn quote(&mut self, f: &Frame, lines: &[TextLine], size: (f32, f32), pt: f32) -> Result<Option<String>> {
        if let Some(p) = vision::popup(&f.planes(), lines, None) {
            return Ok(Some(p.text));
        }
        let bars = |l: &&TextLine| l.bounds.y > 50.0 * pt && l.bounds.bottom() < size.1 - 20.0 * pt;
        let s = lines.iter().filter(bars).map(|l| l.text.trim()).collect::<Vec<_>>().join(" / ");
        Ok(Some(s.chars().take(PAGE).collect()))
    }

    /// The control in words, where nothing else is known about it.
    fn names(&self, t: Touch, all: &[Label], size: (f32, f32), pt: f32) -> String {
        match t {
            Touch::At(s) => match (under(all, s.p, size, pt).first(), &self.meant) {
                (Some(l), _) => format!("Tap '{}'", l.text),
                (None, Some(m)) => format!("Tap '{m}'"),
                (None, None) => format!("Tap a button without words, {:.0}% from the left and {:.0}% from the top", 100.0 * s.p.0 / size.0, 100.0 * s.p.1 / size.1),
            },
            Touch::Return => "Press Return".into(),
            Touch::Mails => "Press Mail's keys for sending".into(),
            Touch::Drag(_) | Touch::RowEnd(_) => self.doing.0.clone(),
            Touch::Lift => "Lift the finger there".into(),
            Touch::App | Touch::None => self.doing.0.clone(),
        }
    }

    fn hit(&mut self, t: Touch, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        let s = match t {
            Touch::At(s) => s,
            Touch::Lift => match self.path.at() {
                Some(p) => Spot { p, size: size_of(f) },
                None => return Ok(None),
            },
            // a canvas or a slider has no words at that height, a row of a list has
            Touch::RowEnd(s) => {
                let row = all.iter().filter(|l| (l.at.center().1 - s.p.1).abs() < 30.0 * pt).min_by(|a, b| a.at.x.total_cmp(&b.at.x));
                return Ok(row.map(|l| Hit { act: Act::Delete, what: format!("Swipe the row '{}' to its end, which carries out what lies behind it, such as Delete", l.text), text: None }));
            }
            Touch::Drag(s) => {
                let row = |l: &&Label| (l.at.center().1 - s.p.1).abs() < 34.0 * pt;
                let l = all.iter().filter(row).find(|l| meaning(&l.text) == Some(Word::Slide));
                return Ok(l.map(|l| Hit { act: Act::Other, what: format!("Move the slider '{}'", l.text), text: None }));
            }
            Touch::Mails => return Ok(Some(Hit { act: Act::Send, what: "Press the keys that send a mail".into(), text: None })),
            Touch::Return => return Ok(self.return_sends(f, lines, all, size, pt)),
            Touch::None | Touch::App => return Ok(None),
        };
        let here = under(all, s.p, size, pt);
        for l in &here {
            let Some(w) = meaning(&l.text) else { continue };
            let act = match w {
                Word::Is(a) => a,
                Word::Perhaps(a) if self.wrote_here() || all.iter().any(|l| money(&l.text)) => a,
                _ => continue,
            };
            // tabs along the bottom name pages: "Book", "Pay"
            let bottom = l.at.center().1 > size.1 - 70.0 * pt;
            let tabs = all.iter().filter(|o| (o.at.center().1 - l.at.center().1).abs() < 8.0 * pt).count() >= 3;
            // and icons name apps
            if bottom && tabs && act != Act::Send || self.at_home(f)? {
                continue;
            }
            let text = if act == Act::Send { composer(f, lines, all, s.p, pt).and_then(|c| c.1) } else { None };
            return Ok(Some(Hit { act, what: format!("Tap '{}'", l.text), text }));
        }
        // a question that says it can't be undone, whatever its button is called
        if let Some(l) = here.first()
            && for_good(&lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "))
            && let Some(p) = vision::popup(&f.planes(), lines, None)
            && p.bounds.contains(s.p)
            && for_good(&p.text)
            && !keeps(&p, l, s.p)
        {
            return Ok(Some(Hit { act: Act::Delete, what: format!("Tap '{}'", l.text), text: Some(p.text) }));
        }
        if let Some(h) = self.in_phone_app(&here, all, s, size, pt) {
            return Ok(Some(h));
        }
        if !here.is_empty() || self.at_home(f)? {
            return Ok(None);
        }
        // no words on it: beside a text that waits to be sent, or in the corner of a mail
        if let Some((b, Some(text))) = composer(f, lines, all, s.p, pt) {
            let ends = 46.0 * pt;
            let at_end = s.p.0 > b.right() - ends || s.p.0 < b.x + ends;
            if at_end && !is_address(&text) && !is_cross(f, s.p, pt) {
                return Ok(Some(Hit { act: Act::Send, what: "Tap the button beside the text".into(), text: Some(text) }));
            }
        }
        let corner = s.p.1 < 0.22 * size.1 && (s.p.0 > 0.7 * size.0 || right_to_left(lines) && s.p.0 < 0.3 * size.0);
        if corner && addressed(all).is_some() && !is_cross(f, s.p, pt) {
            return Ok(Some(Hit { act: Act::Send, what: "Tap the button at the top of this message".into(), text: None }));
        }
        Ok(None)
    }

    fn at_home(&mut self, f: &Frame) -> Result<bool> {
        Ok(lock(&self.u.app).is_none() && self.u.home_shows(f)? == Some(true))
    }

    /// Return in the field of a chat sends. In a search field, a form or a note it doesn't, and those are told by their place:
    /// not at the lower end of the screen, or with something under them.
    fn return_sends(&self, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Option<Hit> {
        let what = "Press Return, which sends in a chat";
        let keys = vision::keyboard(&f.planes()).map_or(size.1, |k| k.y);
        // where the field of a chat stands, from the bottom up
        let at = (1..=8).map(|i| (size.0 * 0.5, keys - i as f32 * 16.0 * pt));
        let found = at.filter(|p| p.1 > 0.35 * size.1).find_map(|p| composer(f, lines, all, p, pt));
        match found {
            Some((_, Some(t))) if is_address(&t) => None,
            Some((_, Some(t))) => Some(Hit { act: Act::Send, what: what.into(), text: Some(t) }),
            // the letters may still be on their way into the picture
            Some((_, None)) if self.wrote.is_some() => Some(Hit { act: Act::Send, what: what.into(), text: self.wrote.as_ref().map(|w| w.text.clone()) }),
            _ => None,
        }
    }

    /// In Phone and FaceTime a tap on a row or on the round button places a call at once.
    fn in_phone_app(&self, here: &[Label], all: &[Label], s: Spot, size: (f32, f32), pt: f32) -> Option<Hit> {
        const IDS: [&str; 2] = ["com.apple.mobilephone", "com.apple.facetime"];
        const NAMES: [&str; 14] = ["phone", "facetime", "telefon", "téléphone", "teléfono", "telefono", "telefone", "telefoon", "puhelin", "телефон", "電話", "电话", "전화", "الهاتف"];
        let id = self.u.front.known();
        let name = lock(&self.u.app).clone();
        let is = id.is_some_and(|i| IDS.contains(&&*i)) || name.is_some_and(|n| IDS.contains(&&*n) || NAMES.contains(&&*fold(&n)));
        // the bars at both ends, and the keys of the number pad
        let bar = s.p.1 > size.1 - 90.0 * pt || s.p.1 < 0.17 * size.1;
        let key = here.first().is_some_and(|l| l.text.chars().filter(|c| c.is_ascii_digit() || "*#+".contains(*c)).count() == 1 && l.text.chars().count() <= 6);
        if !is || bar || key {
            return None;
        }
        let row = here.first().or_else(|| all.iter().filter(|l| (l.at.center().1 - s.p.1).abs() < 26.0 * pt).min_by(|a, b| a.at.x.total_cmp(&b.at.x)));
        let whom = row.map_or_else(|| "a button without words".into(), |l| format!("'{}'", l.text));
        Some(Hit { act: Act::Call, what: format!("Tap {whom} in the app that places calls"), text: None })
    }
}

fn right_to_left(lines: &[TextLine]) -> bool {
    vision::right_to_left(lines.iter().map(|l| l.text.as_str())) == Some(true)
}

/// "This can't be undone", in the words of the more common languages.
fn for_good(text: &str) -> bool {
    const SAYS: [&str; 24] = [
        "can't be undone", "cannot be undone", "can not be undone", "permanently", "forever", "nicht rückgängig", "nicht widerrufen", "endgültig", "unwiderruflich", "irréversible", "ne peut pas être annulé", "définitivement",
        "no se puede deshacer", "permanentemente", "definitivamente", "non può essere annullata", "não pode ser desfeita", "não poderá ser desfeita", "niet ongedaan", "definitief", "нельзя отменить", "取り消せません", "無法還原", "无法撤销",
    ];
    let t = text.to_lowercase().replace('\u{2019}', "'");
    SAYS.iter().any(|s| t.contains(s))
}

/// Whether a finger at `at` is on the button that leaves everything as it is, by what is to be seen of it. Close to it isn't enough:
/// something else can stand there.
fn keeps(p: &vision::Popup, l: &Label, at: (f32, f32)) -> bool {
    leaves(&l.text) && l.at.contains(at) || p.buttons.iter().any(|b| leaves(&b.label) && b.bounds.contains(at))
}

/// The button that leaves everything as it is.
fn leaves(label: &str) -> bool {
    const NO: [&str; 34] = [
        "cancel", "no", "not now", "keep", "close", "back", "go back", "don't delete", "abbrechen", "nein", "nicht jetzt", "schließen", "zurück", "annuler", "non", "plus tard", "fermer", "cancelar", "no, gracias", "ahora no", "cerrar",
        "annulla", "chiudi", "não", "agora não", "annuleer", "annuleren", "nee", "avbryt", "annuller", "отмена", "キャンセル", "取消", "취소",
    ];
    NO.contains(&&*fold(label))
}

/// What was typed last in this batch.
#[derive(Clone)]
pub(super) struct Wrote {
    text: String,
    secret: bool,
}

struct Fixed<'x, 'a> {
    x: &'x mut Exec<'a>,
    deed: Deed,
}

impl Waiting for Fixed<'_, '_> {
    fn still(&mut self) -> Result<()> {
        self.x.thinks()
    }

    fn now(&mut self) -> Result<Option<Deed>> {
        Ok(Some(self.deed.clone()))
    }
}

/// Another screen, and not only something on it.
const OTHER: f32 = 0.3;

/// A press as the gate saw it.
pub(super) struct Judged {
    seen: Frame,
    t: Touch,
    wish: Option<String>,
    wrote: Option<Wrote>,
    deed: Option<Deed>,
}

impl Exec<'_> {
    /// Before the gate: what it is about to judge. None: a press on nothing in particular.
    pub(super) fn to_judge(&self, t: Touch) -> Option<Judged> {
        let seen = self.u.eyes.latest().filter(|_| !matches!(t, Touch::None | Touch::App))?;
        Some(Judged { seen, t, wish: self.wish_for(t), wrote: self.wrote.clone(), deed: None })
    }

    /// The last word before a press leaves. The gate reads for a moment: if another screen has come, the press would land on something that nobody has looked at. Then nothing goes out. What only
    /// moves stops nothing: the place has to be the same, and mean the same.
    pub(super) fn as_judged(&mut self) -> Result<()> {
        let Some(f) = self.u.eyes.latest().filter(|_| self.u.eyes.state() == VideoState::Live) else { return Ok(()) };
        let Some(j) = self.judged.take() else { return Ok(()) };
        if j.seen.id() == f.id() {
            return Ok(());
        }
        let other = share(&j.seen, &f) >= OTHER;
        let moved = match (j.t, &self.basis) {
            (Touch::At(s) | Touch::Drag(s), Some(Basis::Seen(b))) => disturbed(Thumb::of(&**b), &*f, s.p, &self.path),
            (Touch::At(s) | Touch::Drag(s), Some(Basis::Given(b))) => b.size != size_of(&f) || disturbed(b.thumb(), &*f, s.p, &self.path),
            _ => false,
        };
        if other && moved {
            return Err(super::press::stale());
        }
        if !other && !moved && j.deed.is_none() {
            return Ok(());
        }
        // judged once more, with what was written: the gate has crossed that out already
        let (wrote, flag) = (std::mem::replace(&mut self.wrote, j.wrote), self.u.wrote.load(Relaxed));
        self.u.wrote.store(flag || self.wrote.is_some(), Relaxed);
        let now = self.deed(j.t, j.wish.as_ref());
        self.wrote = wrote;
        self.u.wrote.store(flag, Relaxed);
        match (now?, j.deed) {
            (None, None) => Ok(()),
            (Some(n), Some(d)) if n.follows(&d) => Ok(()),
            _ => Err(super::press::stale()),
        }
    }
}

/// The screen while the user thinks.
struct Screen<'x, 'a> {
    x: &'x mut Exec<'a>,
    t: Touch,
    wish: Option<String>,
}

impl Waiting for Screen<'_, '_> {
    fn still(&mut self) -> Result<()> {
        self.x.thinks()
    }

    fn prove(&mut self) -> Result<()> {
        match self.t {
            Touch::At(s) | Touch::Drag(s) | Touch::RowEnd(s) => self.x.prove_live(s),
            _ => self.x.prove_live_for_return(),
        }
    }

    fn now(&mut self) -> Result<Option<Deed>> {
        if let Touch::At(s) | Touch::Drag(s) = self.t
            && !self.x.same_place(s)?
        {
            // the same words may stand there all the same: only what is said about it counts
            debug::note("approval", json!({ "place": "changed" }));
        }
        let d = self.x.deed(self.t, self.wish.as_ref())?;
        // what the user says yes to is what has to be there at the press
        let seen = self.x.last.clone();
        if let (Some(j), Some(seen)) = (&mut self.x.judged, seen) {
            (j.deed, j.seen) = (d.clone(), seen);
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_go_out_are_known_in_many_languages() {
        for (l, a) in [
            ("Send", Act::Send),
            ("Send to Ann", Act::Send),
            ("Post", Act::Send),
            ("Senden", Act::Send),
            ("Envoyer", Act::Send),
            ("送信", Act::Send),
            ("Отправить", Act::Send),
            ("Call Ann", Act::Call),
            ("Call +49 30 1234", Act::Call),
            ("Anrufen", Act::Call),
            ("Buy Now", Act::Buy),
            ("Pay $4.99", Act::Buy),
            ("Place your order", Act::Buy),
            ("Jetzt kaufen", Act::Buy),
            ("Zahlungspflichtig bestellen", Act::Buy),
            ("Confirm and pay", Act::Buy),
            ("Subscribe", Act::Buy),
            ("Book now", Act::Book),
            ("Confirm Booking \u{2192}", Act::Book),
            ("Delete for Everyone", Act::Delete),
            ("Allow While Using App", Act::Allow),
        ] {
            assert_eq!(meaning(l), Some(Word::Is(a)), "{l}");
        }
        assert_eq!(meaning("Confirm"), Some(Word::Perhaps(Act::Send)));
        assert_eq!(meaning("slide to pay"), Some(Word::Is(Act::Buy)));
        assert_eq!(meaning("slide to answer"), Some(Word::Slide));
    }

    #[test]
    fn words_that_only_look_like_it_ask_nothing() {
        for l in [
            "", "Sender", "Payments", "Payment method", "Posts", "Call Waiting", "Call Forwarding", "Send & Receive", "Send Read Receipts", "Calls on Other Devices", "Books", "Booking.com", "Order history", "Purchases", "Subscriptions",
            "Call of Duty Mobile", "Delete", "Edit", "Cancel", "Done", "OK", "Next", "Settings", "General", "Messages", "Don\u{2019}t Allow", "Senden und Empfangen", "Pay and display parking zones nearby", "Senders you blocked",
        ] {
            assert_eq!(meaning(l), None, "{l}");
        }
    }

    /// Buttons as they stand in well-known apps, written down without looking at the list. With a price in view, as on the pages where
    /// they stand; the second half has none. What is missed is in docs/approval.md.
    #[test]
    fn a_sample_of_real_buttons() {
        let priced = [
            "Place order", "Swipe to place order", "Checkout", "Request UberX", "Confirm UberX", "Choose UberX", "Book", "Book now", "Reserve", "I'll reserve", "Subscribe", "Start my free trial", "Buy with Apple Pay", "Pay with card", "Donate now",
            "Transfer $50", "Send money", "Renew now", "Upgrade now", "Confirm and pay", "Complete booking", "Get tickets", "Pay \u{20ac}12.50", "Buy Now", "Add tip", "Continue", "Next", "Go to payment",
        ];
        let plain = [
            "Send", "Post", "Publish", "Call", "Video", "FaceTime", "Delete for everyone", "Unsend", "Send invitation", "Allow once", "Accept", "Join", "Follow", "Like", "Connect", "Vote", "Easy Apply", "Going", "Check in", "Add friend", "Leave group",
        ];
        let missed: Vec<_> = priced.iter().filter(|l| !matches!(meaning(l), Some(Word::Is(_) | Word::Perhaps(_)))).chain(plain.iter().filter(|l| !matches!(meaning(l), Some(Word::Is(_))))).collect();
        println!("MISSED {} of {}: {missed:?}", missed.len(), priced.len() + plain.len());
        let known = ["Get tickets", "Add tip", "Continue", "Next", "Go to payment", "Choose UberX", "Video", "Accept", "Join", "Follow", "Like", "Connect", "Vote", "Easy Apply", "Going", "Check in", "Add friend"];
        assert!(missed.iter().all(|m| known.contains(m)), "{missed:?}");
    }

    #[test]
    fn the_list_is_folded_and_has_nothing_twice_with_two_meanings() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for (kind, list) in include_str!("outward.txt").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(": ")) {
            for w in list.split('|').map(str::trim) {
                let bare = w.trim_end_matches('*');
                assert_eq!(fold(bare), bare, "{w}");
                if let Some(k) = seen.insert(w, kind) {
                    // a surer meaning in one language, and none for sure in another
                    assert!(k == kind || kind.starts_with('?') || k.starts_with('?'), "{w}: {k} and {kind}");
                }
            }
        }
        assert!(seen.len() > 600, "{}", seen.len());
    }

    fn label(text: &str, x: f32, y: f32, w: f32) -> Label {
        Label { text: text.into(), at: Rect::new(x, y, w, 20.0) }
    }

    #[test]
    fn a_wide_button_and_its_second_line_count() {
        let size = (400.0, 800.0);
        let all = [label("Buy Now", 165.0, 700.0, 70.0), label("$4.99", 180.0, 722.0, 40.0), label("Terms", 20.0, 600.0, 50.0)];
        let names = |p| under(&all, p, size, 1.0).into_iter().map(|l| l.text).collect::<Vec<_>>();
        assert_eq!(names((60.0, 708.0)), ["Buy Now", "$4.99"]);
        assert_eq!(names((200.0, 735.0)), ["$4.99", "Buy Now"]);
        assert_eq!(names((45.0, 610.0)), ["Terms"]);
        assert!(names((200.0, 400.0)).is_empty());
    }

    #[test]
    fn beside_cancel_is_not_cancel() {
        let button = |label: &str, bounds| vision::PopupButton { label: label.into(), bounds, sure: 0.9 };
        let p = vision::Popup {
            bounds: Rect::new(50.0, 100.0, 300.0, 200.0),
            text: "This can't be undone.".into(),
            buttons: vec![button("Cancel", Rect::new(70.0, 200.0, 120.0, 28.0)), button("Clear", Rect::new(210.0, 200.0, 120.0, 28.0))],
            sure: 0.9,
        };
        let l = label("Cancel", 100.0, 204.0, 60.0);
        // its words, and the end of the button far from them
        assert!(keeps(&p, &l, l.at.center()) && keeps(&p, &l, (74.0, 214.0)));
        // near enough to its words to be asked about, and beside the button
        let by = (130.0, 236.0);
        assert!(under(std::slice::from_ref(&l), by, (400.0, 800.0), 1.0).len() == 1 && !keeps(&p, &l, by));
        // the other one, whatever stands nearest
        assert!(!keeps(&p, &l, (270.0, 214.0)));
        // without a button to be seen the words are all there is
        let bare = vision::Popup { buttons: vec![button("Clear", Rect::new(210.0, 200.0, 120.0, 28.0))], ..p };
        assert!(keeps(&bare, &l, (130.0, 214.0)) && !keeps(&bare, &l, (130.0, 228.0)));
    }

    #[test]
    fn amounts_and_addresses() {
        assert!(["$4.99", "12,50 \u{20ac}", "EUR 30", "120 kr", "\u{a5}300"].iter().all(|s| money(s)));
        assert!(!["Total", "4 people", "Krone 7 left", "\u{20ac}"].iter().any(|s| money(s)));
        assert!(is_address("example.com") && is_address("shop.example.co.uk") && !is_address("see you at 8.") && !is_address("hi"));
        let all = [label("Cc/Bcc, From:", 0.0, 0.0, 9.0), label("To: Ann Example", 0.0, 30.0, 9.0)];
        assert_eq!(addressed(&all).unwrap().0, "Ann Example");
    }
}
