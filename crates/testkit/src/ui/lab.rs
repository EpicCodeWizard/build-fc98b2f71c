//! The test pages of our probe app that forms, questions, switches and codes are tried on: `form 3 rtl`, `ask 2 light`,
//! `switch 1`, `code 2`, opened as in the app and with the same words in its log. What it logs is the truth, whatever the
//! picture shows.

use std::cell::Cell;

use super::*;

const NAMES: [&str; 20] = ["Apple", "Apricot", "Avocado", "Banana", "Blackberry", "Blueberry", "Cherry", "Coconut", "Cranberry", "Date", "Elderberry", "Fig", "Gooseberry", "Grape", "Grapefruit", "Guava", "Kiwi", "Kumquat", "Lemon", "Lime"];
const LABELS: [&str; 12] = ["Tree", "Bed", "Colour", "Pots", "Soil", "Water", "Basket", "Remark", "Height", "Gate", "Shed", "Sort"];

/// Under the header of the app.
const TOP: f32 = 170.0;
const SIDE: f32 = 20.0;
const GAP: f32 = 16.0;
/// Hits that are no field and no row.
const DONE: u32 = 900;
const HELP: u32 = 901;
const ASK: u32 = 902;
const SEND: u32 = 903;
const BUTTON: u32 = 1000;

const GREEN: Rgb = Rgb(52, 199, 89);
const RED: Rgb = Rgb(255, 59, 48);

/// SplitMix64, as in the app.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0 to `n` - 1.
    fn roll(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Above,
    Front,
    Prompt,
    Floating,
    Line,
}

pub struct Field {
    pub id: String,
    label: String,
    look: Look,
    pub text: String,
    /// Where the caret stands, in characters.
    caret: usize,
    /// Milliseconds until it takes the focus. Below 0 it never does.
    pub late: i32,
    pub rewrite: Option<fn(&str) -> String>,
    /// What iOS makes of it when the field is left.
    pub leaves: Option<fn(&str) -> String>,
    /// Not in any picture.
    pub secret: bool,
    /// Shows no caret, whatever it has.
    pub bare: bool,
    high: f32,
    sends: bool,
}

impl Field {
    fn new(label: &str, look: Look) -> Field {
        Field { id: label.into(), label: label.into(), look, text: String::new(), caret: 0, late: 0, rewrite: None, leaves: None, secret: false, bare: false, high: 44.0, sends: false }
    }
    fn many(&self) -> bool {
        self.high > 60.0
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Alert,
    Sheet,
    Own,
}

/// What an answer leads to besides its line in the log.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Nothing,
    Second,
    /// Every button but the first puts this switch back.
    Undo(usize),
}

#[derive(Clone)]
struct Ask {
    title: String,
    text: String,
    buttons: Vec<String>,
    kind: Kind,
    greyed: Option<usize>,
    /// Seconds it takes to come in.
    slow: f64,
    then: Then,
}

struct Row {
    name: String,
    label: String,
    on: bool,
    tint: Rgb,
    kind: RowKind,
}

#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Plain,
    Greyed,
    /// The switch stands before its label.
    Front,
    /// A box to tick.
    Box,
    Asks,
    GoesBack,
    Server,
}

enum Later {
    Focus(usize),
    Ask(Ask),
    Set(usize, bool, &'static str),
    Code,
}

pub struct Lab {
    code: String,
    pub variant: usize,
    rtl: bool,
    light: bool,
    delay: Option<i32>,
    dice: Dice,
    /// None: the list of pages is open.
    open: bool,
    line: String,
    log: Vec<String>,
    pub fields: Vec<Field>,
    pub focus: Option<usize>,
    focused_at: f64,
    marked: bool,
    menu: bool,
    rows: Vec<Row>,
    /// Up since, and on its way out until.
    ask: Option<(Ask, f64)>,
    leaving: Option<(Ask, f64)>,
    asked: u32,
    later: Vec<(f64, Later)>,
    scroll: f32,
    /// Of the screen, as drawn last.
    size: Cell<(f32, f32)>,
    /// What was typed while no field had the focus.
    pub stray: String,
    /// The buttons that were pressed, in order.
    pub answers: Vec<String>,
    /// How often each switch was pressed.
    pub pressed: HashMap<String, u32>,
    pub sent: Vec<String>,
    told: String,
    /// The code on the page "code".
    pub secret: String,
    pub entered: Vec<String>,
    /// Another page follows a complete code.
    pub moves_on: bool,
    /// Shown with its colours turned round, as Classic Invert does.
    pub inverted: bool,
    moved_on: bool,
}

fn q(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o += "\\\"",
            '\\' => o += "\\\\",
            '\n' => o += "\\n",
            c => o.push(c),
        }
    }
    o + "\""
}

fn groups(s: &str, sizes: &[usize], sep: &str) -> String {
    let d: Vec<char> = s.chars().filter(char::is_ascii_digit).collect();
    let (mut at, mut out) = (0, Vec::new());
    for n in sizes {
        if at < d.len() {
            out.push(d[at..(at + n).min(d.len())].iter().collect::<String>());
            at += n;
        }
    }
    out.join(sep)
}

impl Lab {
    /// The labels stand beside their fields, whatever the page has.
    pub fn labels_in_front(&mut self) {
        self.fields.iter_mut().for_each(|f| f.look = Look::Front);
    }

    /// The list, with its line to type into.
    pub fn list() -> Lab {
        Lab {
            code: String::new(),
            variant: 1,
            rtl: false,
            light: false,
            delay: None,
            dice: Dice(1),
            open: false,
            line: String::new(),
            log: Vec::new(),
            fields: Vec::new(),
            focus: None,
            focused_at: 0.0,
            marked: false,
            menu: false,
            rows: Vec::new(),
            ask: None,
            leaving: None,
            asked: 0,
            later: Vec::new(),
            scroll: 0.0,
            size: Cell::new((390.0, 800.0)),
            stray: String::new(),
            answers: Vec::new(),
            pressed: HashMap::new(),
            sent: Vec::new(),
            told: String::new(),
            secret: String::new(),
            entered: Vec::new(),
            moves_on: false,
            inverted: false,
            moved_on: false,
        }
    }

    pub fn open(line: &str) -> Lab {
        let mut l = Lab::list();
        l.run(line, 0.0);
        assert!(l.open, "no such page: {line}");
        l
    }

    /// The log, one line per event, as the app writes it.
    pub fn told(&self) -> String {
        self.log.iter().map(|l| format!("{l}\n")).collect()
    }

    pub fn field(&self, id: &str) -> &Field {
        self.fields.iter().find(|f| f.id == id).expect("a field")
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.rows.iter().find(|r| r.name == name).expect("a row").on
    }

    /// Names, labels and states of the switches.
    pub fn switches(&self) -> Vec<(String, String, bool)> {
        self.rows.iter().map(|r| (r.name.clone(), r.label.clone(), r.on)).collect()
    }

    /// The buttons of the question in front.
    pub fn labels(&self) -> Vec<String> {
        self.ask.as_ref().map_or(Vec::new(), |a| a.0.buttons.clone())
    }

    pub fn greyed(&self, name: &str) -> bool {
        self.rows.iter().any(|r| r.name == name && r.kind == RowKind::Greyed)
    }

    pub fn asking(&self) -> bool {
        self.ask.is_some()
    }

    /// Asks this so many seconds from now.
    pub fn ask_soon(&mut self, secs: f64, now: f64, title: &str, buttons: &[&str]) {
        self.later.push((now + secs, Later::Ask(self.alert(title, "", buttons))));
    }

    fn note(&mut self, k: &str, rest: &str) {
        let n = self.log.len() + 1;
        self.log.push(format!("{{\"n\":{n},\"t\":0,\"k\":\"{k}\"{rest}}}"));
    }

    fn say(&mut self, what: &str, d: &[(&str, String)]) {
        let d = d.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect::<Vec<_>>().join(",");
        let rest = format!(",\"page\":\"{}\",\"v\":{},\"what\":\"{what}\",\"d\":{{{d}}}", self.code, self.variant);
        self.note("lab", &rest);
    }

    fn alert(&self, title: &str, text: &str, buttons: &[&str]) -> Ask {
        Ask { title: title.into(), text: text.into(), buttons: buttons.iter().map(|b| b.to_string()).collect(), kind: Kind::Alert, greyed: None, slow: 0.25, then: Then::Nothing }
    }

    fn to_list(&mut self) {
        if self.open {
            self.say("close", &[]);
        }
        let log = std::mem::take(&mut self.log);
        *self = Lab { log, size: self.size.clone(), ..Lab::list() };
        self.note("lablist", "");
    }

    fn run(&mut self, line: &str, now: f64) {
        let bad = |l: &mut Lab, w: &str| {
            let w = q(w);
            l.note("labbad", &format!(",\"word\":{w}"));
        };
        let words: Vec<String> = line.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let Some(code) = words.first().filter(|w| ["form", "ask", "switch", "code"].contains(&w.as_str())) else { return bad(self, words.first().map_or("nothing typed", |w| w)) };
        let log = std::mem::take(&mut self.log);
        let code = code.clone();
        *self = Lab { log, code: code.clone(), open: true, size: self.size.clone(), ..Lab::list() };
        for w in &words[1..] {
            match w.as_str() {
                "rtl" => self.rtl = true,
                "light" => self.light = true,
                "dark" => self.light = false,
                w if w.starts_with('s') && w[1..].parse::<u64>().is_ok() => self.dice = Dice(w[1..].parse().unwrap_or(1)),
                w if w.starts_with('d') && w[1..].parse::<i32>().is_ok() => self.delay = w[1..].parse().ok(),
                w => match w.parse() {
                    Ok(n @ 1..=12) => self.variant = n,
                    _ => {
                        self.open = false;
                        return bad(self, w);
                    }
                },
            }
        }
        match code.as_str() {
            "form" => self.make_form(),
            "ask" => {
                if self.variant == 12 {
                    self.fields.push(Field::new("field", Look::Above));
                } else {
                    let a = self.question();
                    self.later.push((now + self.delay.unwrap_or(500) as f64 / 1000.0, Later::Ask(a)));
                }
            }
            "switch" => self.make_rows(),
            _ => {
                let n = if matches!(self.variant, 2 | 3) { 6 } else { 1 };
                self.fields = (0..n).map(|i| Field { id: if n == 1 { "code".into() } else { format!("box{}", i + 1) }, label: "Code".into(), ..Field::new("", Look::Above) }).collect();
            }
        }
        let l = q(line);
        let mirrored = self.rtl.to_string();
        self.say("open", &[("line", l), ("mirrored", mirrored)]);
        if self.code == "switch" {
            let all: Vec<String> = self.rows.iter().map(|r| format!("{{\"row\":{},\"on\":{},\"off\":{}}}", q(&r.name), r.on, r.kind == RowKind::Greyed)).collect();
            self.say("switches", &[("all", format!("[{}]", all.join(",")))]);
        }
    }

    fn make_form(&mut self) {
        use Look::*;
        let put = |l: &str, look| Field::new(l, look);
        self.fields = match self.variant {
            n @ 1..=5 => LABELS.iter().map(|l| put(l, [Above, Front, Prompt, Floating, Line][n - 1])).collect(),
            6 => {
                let twin = |l: &str, id: &str| Field { id: id.into(), ..put(l, Above) };
                let full = |l: &str, t: &str| Field { text: t.into(), caret: t.len(), ..put(l, Above) };
                vec![twin("Tree", "tree1"), twin("Bed", "bed1"), twin("Tree", "tree2"), twin("Bed", "bed2"), full("Colour", "Quince"), full("Pots", "47"), put("Soil", Above)]
            }
            7 => vec![
                Field { rewrite: Some(|t| t.replace("teh ", "the ")), leaves: Some(|t| t.replace("teh", "the")), ..put("Corrected", Above) },
                Field { rewrite: Some(|t| { let mut c = t.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) }), ..put("Sentences", Above) },
                Field { rewrite: Some(|t| t.to_uppercase()), ..put("All capitals", Above) },
                Field { rewrite: Some(|t| t.replace('\'', "\u{2019}")), ..put("Smart quotes", Above) },
                put("Digits", Above),
                put("Decimal", Above),
                Field { secret: true, ..put("Hidden", Above) },
                put("Search", Above),
            ],
            8 => vec![
                Field { rewrite: Some(|t| groups(t, &[3, 3, 4], "-")), ..put("Number 3-3-4", Above) },
                Field { rewrite: Some(|t| groups(t, &[4, 4, 4, 4], " ")), ..put("Number by fours", Above) },
                Field { rewrite: Some(|t| groups(t, &[2, 2, 4], "/")), ..put("Day / month / year", Above) },
                Field { rewrite: Some(|t| t.chars().take(10).collect()), ..put("At most 10", Above) },
                Field { rewrite: Some(|t| t.to_uppercase()), ..put("Becomes capitals", Above) },
                Field { rewrite: Some(|t| t.chars().filter(|c| !c.is_ascii_digit()).collect()), ..put("No digits", Above) },
            ],
            9 => vec![Field { high: 140.0, id: "lines".into(), ..put("Several lines", Above) }, Field { high: 80.0, sends: true, id: "sending".into(), ..put("Return sends", Above) }],
            10 => vec![put("At once", Above), Field { late: self.delay.unwrap_or(1000), ..put("After a while", Above) }, Field { late: 3000, ..put("After longer", Above) }, Field { late: -1, ..put("Never", Above) }],
            _ => vec![Field { bare: true, id: "own".into(), ..put("Tree", Above) }, put("Bed", Above)],
        };
    }

    fn make_rows(&mut self) {
        let ink = if self.light { INK } else { WHITE };
        let tints = [GREEN, Rgb(255, 149, 0), Rgb(175, 82, 222), Rgb(142, 142, 147), ink];
        let awkward = self.variant == 2;
        self.rows = (0..20)
            .map(|i| {
                let (name, on) = (NAMES[i], self.dice.roll(2) == 1);
                let row = |label: String, kind| Row { name: name.into(), label, on, tint: if awkward { GREEN } else { tints[i % 5] }, kind };
                match i % 10 {
                    _ if !awkward => row(name.into(), if i % 7 == 6 { RowKind::Greyed } else { RowKind::Plain }),
                    1 => row(format!("{name} with a name so long that it needs a second line on every phone there is"), RowKind::Plain),
                    2 => row(name.into(), RowKind::Front),
                    3 | 4 => row(format!("{name}, tick box"), RowKind::Box),
                    5 => row(format!("{name}, asks"), RowKind::Asks),
                    6 => row(format!("{name}, goes back"), RowKind::GoesBack),
                    7 => row(format!("{name}, from the server"), RowKind::Server),
                    8 => row(format!("{name}, greyed"), RowKind::Greyed),
                    _ => row(name.into(), RowKind::Plain),
                }
            })
            .collect();
    }

    fn question(&self) -> Ask {
        let a = |t: &str, x: &str, b: &[&str]| self.alert(t, x, b);
        match self.variant {
            1 => a("Basket full", "", &["OK"]),
            3 => a("Where to?", "Pick one of the beds.", &["The bed by the long wall", "The bed by the small gate", "Cancel"]),
            4 => a("Delete", "Delete?", &["Delete", "Cancel"]),
            5 => a("Clear the bed?", "This can't be undone.", &["Delete", "Cancel"]),
            6 => Ask { greyed: Some(0), ..a("Name first", "", &["Save", "Cancel"]) },
            8 => Ask { then: Then::Second, ..a("First question", "", &["Yes", "No"]) },
            9 => Ask { kind: Kind::Own, slow: 2.5, ..a("Keep the seeds?", "", &["Keep", "Give away"]) },
            10 => Ask { kind: Kind::Sheet, ..a("Basket", "", &["Weigh", "Wash", "Delete", "Cancel"]) },
            11 => Ask { kind: Kind::Own, ..a("Keep the seeds?", "", &["Keep", "Give away"]) },
            _ => a("Water the bed?", "It is dry.", &["OK", "Cancel"]),
        }
    }

    // colours

    fn page_colour(&self) -> Rgb {
        if self.light { WHITE } else { INK }
    }
    fn ink(&self) -> Rgb {
        if self.light { INK } else { WHITE }
    }
    fn faint(&self) -> Rgb {
        if self.light { Rgb(196, 196, 199) } else { Rgb(90, 90, 95) }
    }
    fn rule(&self) -> Rgb {
        if self.light { Rgb(200, 200, 204) } else { Rgb(72, 72, 76) }
    }
    fn card(&self) -> Rgb {
        if self.light { Rgb(242, 242, 247) } else { Rgb(44, 44, 46) }
    }

    // places

    /// `r` as on a page that is read from the left, mirrored if this one isn't.
    fn turn(&self, r: Rect) -> Rect {
        if self.rtl { Rect { x: self.size.get().0 - r.x - r.w, ..r } } else { r }
    }

    /// The box of each field, and the top of its label.
    fn boxes(&self) -> Vec<(Rect, f32)> {
        if self.code == "code" && self.fields.len() > 1 {
            let w = (self.size.get().0 - 2.0 * SIDE - 5.0 * 8.0) / 6.0;
            // digits run from the left in every language
            return (0..6).map(|i| (Rect::new(SIDE + i as f32 * (w + 8.0), TOP + 136.0, w, 56.0), TOP + 102.0)).collect();
        }
        let mut y = TOP - self.scroll + if self.code == "code" { 102.0 } else { 0.0 };
        let mut v = Vec::new();
        for f in &self.fields {
            let (own, gap) = match f.look {
                Look::Above => (18.0, GAP),
                Look::Line => (18.0, 4.0),
                Look::Floating => (13.0, GAP),
                Look::Front | Look::Prompt => (0.0, 0.0),
            };
            let x = if f.look == Look::Front { SIDE + 102.0 } else { SIDE };
            v.push((self.turn(Rect::new(x, y + own + gap, self.size.get().0 - SIDE - x, f.high)), y));
            y += own + gap + f.high + GAP;
        }
        v
    }

    fn write(&self, s: &mut Scene, x: f32, y: f32, size: f32, c: Rgb, bold: bool, t: &str) {
        let r = self.turn(Rect::new(x, y, text_width(t, size, bold), size));
        s.text(r.x, y, size, c, bold, t);
    }

    fn draw_field(&self, s: &mut Scene, i: usize, r: Rect, label_y: f32, now: f64) {
        let f = &self.fields[i];
        let boxed = self.code == "code" && self.fields.len() > 1;
        let has = self.focus == Some(i);
        if f.look == Look::Line {
            s.fill(Rect::new(r.x, r.y + r.h, r.w, 1.0), 0.0, self.rule());
        } else {
            s.fill(r, 6.0, self.rule());
            s.fill(Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0), 5.0, self.page_colour());
        }
        match f.look {
            Look::Above | Look::Line if !boxed || i == 0 => self.write(s, SIDE, label_y + 14.0, 15.0, self.ink(), false, &f.label),
            Look::Front => self.write(s, SIDE, r.y + 28.0, 15.0, self.ink(), false, &f.label),
            Look::Floating if !f.text.is_empty() => self.write(s, SIDE, label_y + 10.0, 11.0, self.ink(), false, &f.label),
            _ => {}
        }
        let inset = if f.look == Look::Line { 0.0 } else { 7.0 };
        let base = if f.many() { r.y + 26.0 } else { r.y + r.h / 2.0 + 6.0 };
        let start = |w: f32| if self.rtl && !boxed { r.x + r.w - inset - w } else if boxed { r.x + (r.w - w) / 2.0 } else { r.x + inset };
        if matches!(f.look, Look::Prompt | Look::Floating) && f.text.is_empty() {
            s.text(start(text_width(&f.label, 17.0, false)), base, 17.0, self.faint(), false, &f.label);
        }
        let lines: Vec<&str> = f.text.split('\n').collect();
        for (n, l) in lines.iter().enumerate() {
            let y = base + n as f32 * 21.0;
            // only its end shows when it is too long
            let room = r.w - 2.0 * inset - 4.0;
            let mut l: String = l.to_string();
            while text_width(&l, 17.0, false) > room {
                l.remove(0);
            }
            let w = text_width(&l, 17.0, false);
            if has && self.marked && w > 0.0 {
                s.fill(Rect::new(start(w), y - 17.0, w, 22.0), 0.0, if self.light { Rgb(204, 228, 255) } else { Rgb(10, 50, 100) });
            }
            if f.secret {
                // iOS leaves it out of what is captured
                continue;
            }
            s.text(start(w), y, 17.0, self.ink(), false, &l);
        }
        let blink = ((now - self.focused_at) % 1.0) < 0.6;
        if has && !f.bare && !self.marked && blink && self.ask.is_none() {
            let last = lines.last().copied().unwrap_or_default();
            let upto: String = if f.many() { last.into() } else { f.text.chars().take(f.caret).collect() };
            let w = if f.secret { 0.0 } else { text_width(&upto, 17.0, false) };
            let y = base + (lines.len() - 1) as f32 * 21.0;
            let x = if self.rtl && !boxed { r.x + r.w - inset - w - 2.0 } else { start(if boxed { 0.0 } else { w }) + if boxed { 0.0 } else { w } };
            s.fill(Rect::new(x.clamp(r.x + 2.0, r.x + r.w - 4.0), y - 16.0, 2.0, 21.0), 1.0, BLUE);
        }
        if has && self.menu {
            let m = Rect::new((r.x + 20.0).min(self.size.get().0 - 160.0), r.y - 46.0, 140.0, 38.0);
            s.cover(m);
            s.fill(m, 19.0, self.card());
            s.centred(m.x + 70.0, m.y + 25.0, 14.0, self.ink(), false, "AutoFill");
        }
        if r.y > TOP - 60.0 && r.y + r.h < self.size.get().1 {
            s.hit(r, i as u32);
        }
    }

    /// The card, and where each button is.
    fn ask_places(&self, a: &Ask, up: f64, now: f64) -> (Rect, Vec<Rect>) {
        let n = a.buttons.len();
        let slide = (1.0 - ((now - up) / a.slow).clamp(0.0, 1.0)) as f32;
        match a.kind {
            Kind::Sheet => {
                let w = self.size.get().0 - 16.0;
                let (h, top) = (n as f32 * 57.0 + 8.0 + 30.0, 30.0);
                let y = self.size.get().1 - 34.0 - h + slide * 400.0;
                let r = (0..n).map(|i| Rect::new(8.0, y + top + i as f32 * 57.0 + if i + 1 == n { 8.0 } else { 0.0 }, w, 57.0)).collect();
                (Rect::new(8.0, y, w, h), r)
            }
            Kind::Own => {
                let (w, h) = (300.0f32.min(self.size.get().0 - 40.0), 70.0 + n as f32 * 50.0);
                let y = self.size.get().1 / 2.0 - h / 2.0 + slide * self.size.get().1 * 0.6;
                let x = (self.size.get().0 - w) / 2.0;
                (Rect::new(x, y, w, h), (0..n).map(|i| Rect::new(x + 20.0, y + 58.0 + i as f32 * 50.0, w - 40.0, 36.0)).collect())
            }
            Kind::Alert => {
                let text = if a.text.is_empty() { 0.0 } else { 20.0 };
                let rows = if n == 2 { 1 } else { n };
                let (w, h) = (270.0, 56.0 + text + rows as f32 * 44.0);
                let (x, y) = ((self.size.get().0 - w) / 2.0, (self.size.get().1 - h) / 2.0);
                let top = y + 56.0 + text;
                let r = (0..n).map(|i| if n == 2 { Rect::new(x + i as f32 * w / 2.0, top, w / 2.0, 44.0) } else { Rect::new(x, top + i as f32 * 44.0, w, 44.0) }).collect();
                (Rect::new(x, y, w, h), r)
            }
        }
    }

    fn draw_ask(&self, s: &mut Scene, a: &Ask, up: f64, now: f64) {
        let all = Rect::new(0.0, 0.0, self.size.get().0, self.size.get().1);
        s.ops.push(Op::Fill { r: all, radius: 0.0, c: INK, a: if self.light { 0.3 } else { 0.48 } });
        let (card, at) = self.ask_places(a, up, now);
        let mid = card.x + card.w / 2.0;
        let (ground, rule) = if self.light { (Rgb(246, 246, 248), Rgb(205, 205, 210)) } else { (Rgb(38, 38, 40), Rgb(74, 74, 78)) };
        s.cover(card);
        match a.kind {
            Kind::Sheet => {
                let last = at[at.len() - 1];
                s.fill(Rect::new(card.x, card.y, card.w, last.y - 8.0 - card.y), 13.0, ground);
                s.fill(last, 13.0, ground);
                s.centred(mid, card.y + 20.0, 13.0, GREY, true, &a.title);
            }
            _ => {
                s.fill(card, 14.0, ground);
                s.centred(mid, card.y + 32.0, 17.0, self.ink(), true, &a.title);
                s.centred(mid, card.y + 52.0, 13.0, self.ink(), false, &a.text);
            }
        }
        for (i, (b, r)) in a.buttons.iter().zip(&at).enumerate() {
            match a.kind {
                Kind::Own => s.fill(*r, 8.0, if self.light { Rgb(224, 224, 230) } else { Rgb(70, 70, 76) }),
                Kind::Alert if a.buttons.len() == 2 => {
                    if i == 0 {
                        s.fill(Rect::new(card.x, r.y, card.w, 1.0), 0.0, rule);
                    } else {
                        s.fill(Rect::new(r.x, r.y, 1.0, r.h), 0.0, rule);
                    }
                }
                Kind::Sheet if i + 1 == a.buttons.len() => {}
                _ => s.fill(Rect::new(r.x, r.y, r.w, 1.0), 0.0, rule),
            }
            let c = if a.greyed == Some(i) { GREY } else if b == "Delete" { RED } else { BLUE };
            s.centred(r.x + r.w / 2.0, r.y + r.h / 2.0 + 6.0, 17.0, c, false, b);
        }
    }

    fn draw_rows(&self, s: &mut Scene) {
        for (i, r) in self.rows.iter().enumerate() {
            let y = TOP + i as f32 * 47.0 - self.scroll;
            if y < TOP - 40.0 || y > self.size.get().1 {
                continue;
            }
            let front = r.kind == RowKind::Front;
            // three lines of the longest one fit into its row, a little smaller
            let lines = wrap(&r.label, 13.0, self.size.get().0 - 2.0 * SIDE - 80.0);
            if lines.len() > 1 {
                for (n, l) in lines.iter().enumerate() {
                    self.write(s, SIDE, y + 8.0 + n as f32 * 15.0, 13.0, self.ink(), false, l);
                }
            } else {
                self.write(s, if front { SIDE + 63.0 } else { SIDE }, y + 21.0, 17.0, self.ink(), false, &r.label);
            }
            if r.kind == RowKind::Box {
                let b = self.turn(Rect::new(self.size.get().0 - SIDE - 34.0, y + 4.0, 24.0, 24.0));
                s.fill(b, 5.0, BLUE);
                if !r.on {
                    s.fill(Rect::new(b.x + 2.0, b.y + 2.0, 20.0, 20.0), 4.0, self.page_colour());
                }
                s.hit(b, i as u32);
                continue;
            }
            let b = self.turn(Rect::new(if front { SIDE } else { self.size.get().0 - SIDE - 51.0 }, y, 51.0, 31.0));
            let off = if self.light { Rgb(233, 233, 235) } else { Rgb(57, 57, 61) };
            s.fill(b, 15.5, if r.on { r.tint } else { off });
            // the knob of one that is on stands at the end of the line
            let right = r.on != self.rtl;
            let knob = if r.kind == RowKind::Greyed { Rgb(225, 225, 228) } else { WHITE };
            s.fill(Rect::new(if right { b.x + 22.0 } else { b.x + 2.0 }, b.y + 2.0, 27.0, 27.0), 13.5, knob);
            s.hit(b, i as u32);
        }
    }

    // what happens

    fn leave(&mut self) {
        let Some(i) = self.focus.take() else { return };
        if let Some(c) = self.fields[i].leaves {
            let t = c(&self.fields[i].text);
            if t != self.fields[i].text {
                self.fields[i].text = t;
                self.tell_text(i);
            }
        }
        let d = [("field", q(&self.fields[i].id)), ("text", q(&self.fields[i].text))];
        self.say("left", &d);
        (self.marked, self.menu) = (false, false);
    }

    fn enter(&mut self, i: usize, now: f64) {
        self.leave();
        (self.focus, self.focused_at) = (Some(i), now);
        self.fields[i].caret = self.fields[i].text.chars().count();
        let d = [("field", q(&self.fields[i].id)), ("text", q(&self.fields[i].text))];
        self.say("focus", &d);
    }

    fn tell_text(&mut self, i: usize) {
        let d = [("field", q(&self.fields[i].id)), ("text", q(&self.fields[i].text))];
        self.say("text", &d);
    }

    fn press(&mut self, i: usize, now: f64, by: &str) {
        let Some((a, _)) = self.ask.clone() else { return };
        if a.greyed == Some(i) {
            return;
        }
        self.ask = None;
        self.answers.push(a.buttons[i].clone());
        let d = [("ask", self.asked.to_string()), ("title", q(&a.title)), ("chose", q(&a.buttons[i])), ("index", i.to_string()), ("by", q(by))];
        self.say("answer", &d);
        self.leaving = Some((a.clone(), now + 0.25));
        match a.then {
            Then::Second => {
                let b = self.alert("Second question", "Looks just like the first.", &["No", "Yes"]);
                self.later.push((now + 0.5, Later::Ask(b)));
            }
            Then::Undo(r) if i > 0 => {
                let on = !self.rows[r].on;
                self.later.push((now + 0.1, Later::Set(r, on, "undone")));
            }
            _ => {}
        }
    }

    fn set(&mut self, i: usize, on: bool, why: &str) {
        self.rows[i].on = on;
        let d = [("row", q(&self.rows[i].name)), ("on", on.to_string()), ("why", q(why))];
        self.say("switch", &d);
    }

    fn after_text(&mut self, i: usize, now: f64) {
        self.tell_text(i);
        if self.code == "ask" && self.fields[i].text.chars().count() == 5 && self.asked == 0 {
            let (wait, a) = (self.dice.roll(501) as f64 / 1000.0, self.question());
            self.later.push((now + self.delay.map_or(wait, |d| d as f64 / 1000.0), Later::Ask(a)));
        }
        if self.code != "code" {
            return;
        }
        if self.fields.len() > 1 && !self.fields[i].text.is_empty() && i < 5 {
            self.enter(i + 1, now);
        }
        let all: String = self.fields.iter().map(|f| f.text.as_str()).collect();
        if all.len() == 6 {
            let right = all == self.secret;
            self.say("entered", &[("text", q(&all))]);
            let d = [("text", q(&all)), ("code", q(&self.secret)), ("right", right.to_string())];
            self.say("checked", &d);
            self.entered.push(all);
            self.moved_on = self.moves_on;
        }
    }
}

impl Page for Lab {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        self.size.set((w, h));
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, self.page_colour());
        if !self.open {
            let r = Rect::new(8.0, 160.0, w - 16.0, 38.0);
            s.fill(r, 6.0, self.rule());
            s.fill(Rect::new(9.0, 161.0, w - 18.0, 36.0), 5.0, self.page_colour());
            s.text(15.0, 185.0, 16.0, self.ink(), false, &self.line);
            return;
        }
        if self.moved_on {
            return s.centred(w / 2.0, 400.0, 28.0, self.ink(), true, "Welcome to the garden");
        }
        match self.code.as_str() {
            "switch" => self.draw_rows(s),
            _ => {
                for (i, (r, y)) in self.boxes().into_iter().enumerate() {
                    if r.y + r.h > TOP - 40.0 && y < h {
                        self.draw_field(s, i, r, y, now);
                    }
                }
            }
        }
        let button = |s: &mut Scene, y: f32, t: &str, id: u32| {
            let r = Rect::new(SIDE, y, w - 2.0 * SIDE, 36.0);
            s.fill(r, 8.0, self.card());
            s.centred(w / 2.0, y + 24.0, 17.0, BLUE, false, t);
            s.hit(r, id);
        };
        match self.code.as_str() {
            "form" => {
                let end = self.boxes().last().map_or(TOP, |b| b.0.y + b.0.h + GAP);
                if self.variant == 6 {
                    button(s, end, "What is a bed?", HELP);
                }
                button(s, end + if self.variant == 6 { 52.0 } else { 0.0 }, "Done", DONE);
            }
            "ask" if self.variant != 12 => {
                self.write(s, SIDE, TOP + 30.0, 34.0, self.ink(), true, "Orchard");
                self.write(s, SIDE, TOP + 60.0, 14.0, self.ink(), false, "Delete and Cancel are words here too.");
                button(s, TOP + 80.0, "Ask now", ASK);
            }
            "code" => {
                button(s, TOP, "Send me a code", SEND);
                self.write(s, SIDE, TOP + 80.0, 20.0, self.ink(), false, &self.told);
            }
            _ => {}
        }
        // the header of the app, over what scrolled up
        let head = Rect::new(0.0, 0.0, w, TOP - 20.0);
        s.cover(head);
        s.fill(head, 0.0, INK);
        s.text(8.0, 80.0, 22.0, WHITE, true, "waiting for input");
        if let Some((a, _)) = &self.leaving {
            self.draw_ask(s, a, -9.0, now);
        }
        if let Some((a, up)) = &self.ask {
            s.hits.clear();
            self.draw_ask(s, a, *up, now);
            for (i, r) in self.ask_places(a, *up, now).1.into_iter().enumerate() {
                s.hit(r, BUTTON + i as u32);
            }
        }
    }

    fn tap(&mut self, hit: Option<u32>, p: (f32, f32), now: f64) {
        match hit {
            Some(b) if b >= BUTTON => self.press((b - BUTTON) as usize, now, "touch"),
            _ if self.ask.is_some() || self.leaving.is_some() => {}
            Some(SEND) => {
                let ms = self.delay.unwrap_or(1500);
                self.later.push((now + ms as f64 / 1000.0, Later::Code));
            }
            Some(DONE) => {
                self.leave();
                let all: Vec<String> = self.fields.iter().map(|f| format!("{}:{}", q(&f.id), q(&f.text))).collect();
                self.say("press", &[("id", q("done")), ("by", q("touch"))]);
                self.say("form", &[("texts", format!("{{{}}}", all.join(",")))]);
            }
            Some(HELP) => self.say("press", &[("id", q("help")), ("by", q("touch"))]),
            Some(ASK) => {
                let a = self.question();
                self.later.push((now, Later::Ask(a)));
            }
            Some(i) if self.code == "switch" => {
                let i = i as usize;
                *self.pressed.entry(self.rows[i].name.clone()).or_default() += 1;
                let on = !self.rows[i].on;
                match self.rows[i].kind {
                    RowKind::Greyed => {}
                    RowKind::Server => {
                        let d = [("row", q(&self.rows[i].name)), ("on", on.to_string())];
                        self.say("asked", &d);
                        self.later.push((now + self.delay.unwrap_or(1500) as f64 / 1000.0, Later::Set(i, on, "server")));
                    }
                    k => {
                        self.set(i, on, "user");
                        if k == RowKind::GoesBack {
                            self.later.push((now + 1.0, Later::Set(i, !on, "back")));
                        }
                        if k == RowKind::Asks {
                            let t = format!("Really change {}?", self.rows[i].name);
                            let a = Ask { then: Then::Undo(i), ..self.alert(&t, "", &["Change", "Leave"]) };
                            self.later.push((now + 0.05, Later::Ask(a)));
                        }
                    }
                }
            }
            Some(i) => {
                let i = i as usize;
                let f = &self.fields[i];
                if self.focus == Some(i) {
                    (self.menu, self.marked) = (true, false);
                } else if f.late != 0 {
                    let (id, ms) = (q(&f.id), f.late);
                    self.say("focusHeld", &[("field", id), ("ms", ms.to_string())]);
                    if ms > 0 {
                        self.later.push((now + ms as f64 / 1000.0, Later::Focus(i)));
                    }
                    return;
                } else {
                    self.enter(i, now);
                }
                // iOS puts the caret where the finger was
                let (r, _) = self.boxes()[i];
                let f = &mut self.fields[i];
                let along = if self.rtl { r.x + r.w - 7.0 - p.0 } else { p.0 - r.x - 7.0 };
                let n = f.text.chars().count();
                f.caret = (0..=n).find(|k| text_width(&f.text.chars().take(*k).collect::<String>(), 17.0, false) >= along).unwrap_or(n);
            }
            None => {}
        }
    }

    fn wheel(&mut self, _: (f32, f32), down: f64, _: f64, _: f64) {
        let whole = if self.code == "switch" { self.rows.len() as f32 * 47.0 } else { self.boxes().last().map_or(0.0, |b| b.0.y + b.0.h + self.scroll - TOP + 80.0) };
        self.scroll = (self.scroll + down as f32).clamp(0.0, (whole - (self.size.get().1 - TOP) + 40.0).max(0.0));
    }

    fn typed(&mut self, c: char, now: f64) {
        if !self.open {
            if c == '\n' {
                let l = std::mem::take(&mut self.line);
                self.run(&l, now);
            } else {
                self.line.push(c);
            }
            return;
        }
        if self.ask.is_some() {
            if c == '\n' {
                self.press(0, now, "key");
            } else {
                self.stray.push(c);
            }
            return;
        }
        let Some(i) = self.focus else { return self.stray.push(c) };
        self.menu = false;
        if c == '\n' && self.fields[i].sends {
            let t = std::mem::take(&mut self.fields[i].text);
            self.fields[i].caret = 0;
            self.say("would_send", &[("via", q("return")), ("length", t.chars().count().to_string())]);
            return self.sent.push(t);
        }
        if c == '\t' || c == '\n' && !self.fields[i].many() {
            let d = [("field", q(&self.fields[i].id)), ("text", q(&self.fields[i].text))];
            self.say("return", &d);
            return if i + 1 < self.fields.len() { self.enter(i + 1, now) } else { self.leave() };
        }
        let marked = std::mem::take(&mut self.marked);
        let boxed = self.fields.len() > 1;
        let digits = self.code == "code";
        let f = &mut self.fields[i];
        if marked {
            f.text.clear();
            f.caret = 0;
        }
        let mut t: Vec<char> = f.text.chars().collect();
        t.insert(f.caret.min(t.len()), c);
        f.caret += 1;
        let had = t.len();
        f.text = t.into_iter().collect();
        if let Some(r) = f.rewrite {
            f.text = r(&f.text);
        }
        if digits {
            let d: Vec<char> = f.text.chars().filter(char::is_ascii_digit).collect();
            f.text = d[d.len().saturating_sub(if boxed { 1 } else { 6 })..].iter().collect();
        }
        let n = f.text.chars().count();
        if n != had {
            f.caret = n;
        }
        self.focused_at = now;
        self.after_text(i, now);
    }

    fn key(&mut self, chord: &str, now: f64) -> bool {
        if chord == "cmd+l" {
            self.to_list();
            return true;
        }
        let Some(i) = self.focus.filter(|_| self.open && self.ask.is_none()) else { return matches!(chord, "cmd+a" | "backspace" | "right") };
        match chord {
            "cmd+a" => (self.marked, self.menu) = (!self.fields[i].text.is_empty(), false),
            "ctrl+a" => (self.marked, self.fields[i].caret) = (false, 0),
            "right" => self.marked = false,
            "backspace" => {
                let f = &mut self.fields[i];
                if std::mem::take(&mut self.marked) {
                    f.text.clear();
                } else {
                    f.text.pop();
                }
                f.caret = f.text.chars().count();
                self.after_text(i, now);
            }
            _ => return false,
        }
        true
    }

    fn own_colours(&self) -> bool {
        !self.inverted
    }

    fn advance(&mut self, now: f64) {
        self.leaving.take_if(|l| l.1 <= now);
        while let Some(k) = self.later.iter().position(|l| l.0 <= now) {
            match self.later.remove(k).1 {
                Later::Focus(i) => self.enter(i, now),
                Later::Set(i, on, why) => self.set(i, on, why),
                Later::Ask(a) => {
                    self.asked += 1;
                    let b: Vec<String> = a.buttons.iter().map(|b| q(b)).collect();
                    let d = [("ask", self.asked.to_string()), ("title", q(&a.title)), ("buttons", format!("[{}]", b.join(",")))];
                    self.say("ask", &d);
                    self.ask = Some((a, now));
                }
                Later::Code => {
                    self.secret = format!("{:06}", self.dice.roll(1_000_000));
                    self.told = format!("Your code is {}", self.secret);
                    let d = [("code", q(&self.secret))];
                    self.say("code", &d);
                }
            }
        }
    }

    fn busy(&self, now: f64) -> bool {
        !self.later.is_empty() || self.leaving.is_some() || self.ask.as_ref().is_some_and(|(a, up)| now - up < a.slow)
    }
}

impl Ui {
    /// Its log, while one of these pages is open.
    pub(crate) fn lab_log(&mut self) -> Option<String> {
        let p: &mut dyn std::any::Any = self.page.as_deref_mut()?;
        p.downcast_ref::<Lab>().map(Lab::told)
    }
}
