//! Made-up screens in iOS style, with the text and place of every label. No real screen is used.
#![allow(dead_code)]

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};
use capture::Planes;
use vision::Rect;

pub struct Label {
    pub text: String,
    pub bounds: Rect,
}

pub struct Screen {
    pub name: String,
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub thumb: Vec<u8>,
    pub id: u64,
    pub labels: Vec<Label>,
}

impl Screen {
    pub fn planes(&self) -> Planes<'_> {
        let c = self.w.div_ceil(2);
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: self.w, stride_u: c, stride_v: c, width: self.w as u32, height: self.h as u32 }
    }
}

impl phone::Picture for Screen {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
    fn planes(&self) -> Planes<'_> {
        Screen::planes(self)
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.thumb, self.w / 8, self.h / 8)
    }
}

pub struct Fonts {
    regular: FontVec,
    bold: FontVec,
}

/// Segoe UI and Arial: one wide and open, one close to Apple's Helvetica heritage.
pub fn fonts() -> Vec<Fonts> {
    let load = |n: &str| FontVec::try_from_vec(std::fs::read(format!("C:/Windows/Fonts/{n}")).ok()?).ok();
    [("segoeui.ttf", "seguisb.ttf"), ("arial.ttf", "arialbd.ttf")]
        .into_iter()
        .filter_map(|(r, b)| Some(Fonts { regular: load(r)?, bold: load(b)? }))
        .collect()
}

type Rgb = [u8; 3];

struct Theme {
    dark: bool,
    page: Rgb,
    card: Rgb,
    ink: Rgb,
    grey: Rgb,
    line: Rgb,
}

const LIGHT: Theme = Theme { dark: false, page: [242, 242, 247], card: [255, 255, 255], ink: [0, 0, 0], grey: [138, 138, 142], line: [198, 198, 200] };
const DARK: Theme = Theme { dark: true, page: [0, 0, 0], card: [28, 28, 30], ink: [255, 255, 255], grey: [152, 152, 159], line: [56, 56, 58] };
const BLUE: Rgb = [0, 122, 255];
const GREEN: Rgb = [52, 199, 89];
const RED: Rgb = [255, 59, 48];
const WHITE: Rgb = [255, 255, 255];

/// Draws in points, `k` pixels each.
struct Page<'a> {
    px: Vec<Rgb>,
    w: usize,
    h: usize,
    k: f32,
    f: &'a Fonts,
    t: &'a Theme,
    labels: Vec<Label>,
}

#[derive(Clone, Copy)]
enum At {
    Left,
    Center,
    Right,
}

impl Page<'_> {
    fn width(&self) -> f32 {
        self.w as f32 / self.k
    }
    fn height(&self) -> f32 {
        self.h as f32 / self.k
    }
    fn blend(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            let p = &mut self.px[y as usize * self.w + x as usize];
            for i in 0..3 {
                p[i] = (p[i] as f32 + (c[i] as f32 - p[i] as f32) * a).round() as u8;
            }
        }
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb) {
        let k = self.k;
        let (x, y, w, h, r) = (x * k, y * k, w * k, h * k, r * k);
        for py in y as i32..=(y + h) as i32 {
            for px in x as i32..=(x + w) as i32 {
                let dx = ((px as f32 + 0.5 - x - w / 2.0).abs() - (w / 2.0 - r)).max(0.0);
                let dy = ((py as f32 + 0.5 - y - h / 2.0).abs() - (h / 2.0 - r)).max(0.0);
                let a = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.blend(px, py, c, a);
                }
            }
        }
    }
    /// `y` is the middle of the text. Returns its width in points.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, s: &str, x: f32, y: f32, size: f32, bold: bool, c: Rgb, at: At) -> f32 {
        let f = if bold { &self.f.bold } else { &self.f.regular };
        let em = f.units_per_em().unwrap_or(1000.0);
        // ab_glyph scales by line height, designers by em
        let scale = PxScale::from(size * self.k * f.height_unscaled() / em);
        let sf = f.as_scaled(scale);
        let mut glyphs = Vec::new();
        let (mut pen, mut last) = (0.0, None);
        for ch in s.chars() {
            let id = f.glyph_id(ch);
            if let Some(l) = last {
                pen += sf.kern(l, id);
            }
            glyphs.push((id, pen));
            pen += sf.h_advance(id);
            last = Some(id);
        }
        let x0 = x * self.k
            - match at {
                At::Left => 0.0,
                At::Center => pen / 2.0,
                At::Right => pen,
            };
        let base = y * self.k + size * self.k * 0.36;
        let mut dots = Vec::new();
        let mut b = Rect::default();
        for (id, pen) in glyphs {
            if let Some(o) = f.outline_glyph(id.with_scale_and_position(scale, point(x0 + pen, base))) {
                let r = o.px_bounds();
                b = b.union(&Rect::new(r.min.x, r.min.y, r.width(), r.height()));
                o.draw(|gx, gy, a| dots.push((r.min.x as i32 + gx as i32, r.min.y as i32 + gy as i32, a)));
            }
        }
        for (x, y, a) in dots {
            self.blend(x, y, c, a.min(1.0));
        }
        self.labels.push(Label { text: s.into(), bounds: b });
        pen / self.k
    }
    fn status(&mut self) {
        let ink = self.t.ink;
        self.text("9:41", 42.0, 28.0, 17.0, true, ink, At::Left);
        let w = self.width();
        for i in 0..4 {
            self.rect(w - 90.0 + 5.0 * i as f32, 31.0 - 2.5 * i as f32, 3.0, 4.0 + 2.5 * i as f32, 1.0, ink);
        }
        self.rect(w - 42.0, 22.0, 25.0, 12.0, 3.5, ink);
    }
    fn back(&mut self, s: &str, title: &str) {
        let (w, ink) = (self.width(), self.t.ink);
        self.text(s, 26.0, 66.0, 17.0, false, BLUE, At::Left);
        self.text(title, w / 2.0, 66.0, 17.0, true, ink, At::Center);
    }
    fn switch(&mut self, x: f32, y: f32, on: bool) {
        let c = if on {
            GREEN
        } else if self.t.dark {
            [57, 57, 61]
        } else {
            [233, 233, 234]
        };
        self.rect(x, y - 15.5, 51.0, 31.0, 15.5, c);
        self.rect(x + if on { 22.0 } else { 2.0 }, y - 13.5, 27.0, 27.0, 13.5, WHITE);
    }
    /// Rows of `(label, value)`; `on`/`off` draw a switch. Returns the y after it.
    fn card(&mut self, top: f32, rows: &[(&str, &str)], icons: bool) -> f32 {
        let (w, t) = (self.width(), self.t);
        self.rect(16.0, top, w - 32.0, 44.0 * rows.len() as f32, 10.0, t.card);
        for (i, (l, v)) in rows.iter().enumerate() {
            let y = top + 22.0 + 44.0 * i as f32;
            let mut x = 32.0;
            if icons {
                let c = [BLUE, GREEN, RED, [142, 142, 147], [255, 149, 0]][i % 5];
                self.rect(x, y - 14.5, 29.0, 29.0, 6.5, c);
                self.rect(x + 8.0, y - 7.0, 13.0, 13.0, 6.5, WHITE);
                x += 45.0;
            }
            self.text(l, x, y, 17.0, false, t.ink, At::Left);
            match *v {
                "on" | "off" => self.switch(w - 83.0, y, *v == "on"),
                "" => {}
                v => {
                    self.text(v, w - 46.0, y, 17.0, false, t.grey, At::Right);
                }
            }
            if i > 0 {
                self.rect(x, y - 22.0, w - 16.0 - x, 0.34, 0.0, t.line);
            }
        }
        top + 44.0 * rows.len() as f32
    }
    fn header(&mut self, s: &str, y: f32) {
        let g = self.t.grey;
        self.text(s, 32.0, y, 13.0, false, g, At::Left);
    }
    fn paragraph(&mut self, s: &str, x: f32, y: f32, size: f32, most: usize, c: Rgb) -> f32 {
        let (mut line, mut y) = (String::new(), y);
        for w in s.split(' ') {
            if line.len() + w.len() + 1 > most {
                self.text(&line, x, y, size, false, c, At::Left);
                y += size * 1.35;
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(w);
        }
        self.text(&line, x, y, size, false, c, At::Left);
        y + size * 1.35
    }
    fn keyboard(&mut self) {
        let (w, h, t) = (self.width(), self.height(), self.t);
        let top = h - 300.0;
        // it covers what is behind it
        self.labels.retain(|l| l.bounds.bottom() < top * self.k);
        self.rect(0.0, top, w, 300.0, 0.0, if t.dark { [43, 43, 45] } else { [209, 211, 217] });
        let key = if t.dark { [107, 107, 110] } else { WHITE };
        let kw = (w - 6.0) / 10.0;
        for (r, s) in ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"].iter().enumerate() {
            let x0 = (w - kw * s.len() as f32) / 2.0;
            for (i, c) in s.chars().enumerate() {
                let (x, y) = (x0 + kw * i as f32, top + 50.0 + 54.0 * r as f32);
                self.rect(x + 3.0, y, kw - 6.0, 42.0, 5.0, key);
                self.text(&c.to_string(), x + kw / 2.0, y + 21.0, 22.0, false, t.ink, At::Center);
            }
        }
        let y = top + 212.0;
        self.rect(3.0, y, 88.0, 42.0, 5.0, key);
        self.text("123", 47.0, y + 21.0, 16.0, false, t.ink, At::Center);
        self.rect(97.0, y, w - 194.0, 42.0, 5.0, key);
        self.text("space", w / 2.0, y + 21.0, 16.0, false, t.ink, At::Center);
        self.rect(w - 91.0, y, 88.0, 42.0, 5.0, BLUE);
        self.text("return", w - 47.0, y + 21.0, 16.0, false, WHITE, At::Center);
        // single letters aren't labels anyone taps by OCR
        self.labels.retain(|l| l.text.chars().count() > 1);
    }
}

const PAGES: [&str; 14] = ["settings", "general", "about", "wifi", "messages", "chat", "mail", "dialog", "article", "home", "lock", "small", "code", "store"];
/// The ones that make sense on their side.
const WIDE: [&str; 6] = ["settings", "general", "wifi", "mail", "article", "store"];

fn draw(p: &mut Page, name: &str) {
    let (w, h, t) = (p.width(), p.height(), p.t);
    let (ink, grey) = (t.ink, t.grey);
    match name {
        "settings" => {
            p.status();
            p.text("Settings", 18.0, 108.0, 34.0, true, ink, At::Left);
            p.rect(16.0, 135.0, w - 32.0, 36.0, 10.0, if t.dark { [28, 28, 30] } else { [227, 227, 232] });
            p.text("Search", 44.0, 153.0, 17.0, false, grey, At::Left);
            let y = p.card(190.0, &[("Airplane Mode", "off"), ("Wi-Fi", "HomeNet_5G"), ("Bluetooth", "On"), ("Cellular", ""), ("Personal Hotspot", "Off")], true);
            let y = p.card(y + 35.0, &[("Notifications", ""), ("Sounds & Haptics", ""), ("Focus", ""), ("Screen Time", "")], true);
            p.card(y + 35.0, &[("General", ""), ("Accessibility", ""), ("Privacy & Security", "")], true);
        }
        "general" => {
            p.status();
            p.back("Settings", "General");
            let y = p.card(100.0, &[("About", ""), ("Software Update", ""), ("AirDrop", ""), ("AirPlay & Continuity", ""), ("Picture in Picture", "")], false);
            let y = p.card(y + 35.0, &[("iPhone Storage", ""), ("Background App Refresh", "")], false);
            let y = p.card(y + 35.0, &[("Date & Time", ""), ("Keyboard", ""), ("Fonts", ""), ("Language & Region", ""), ("Dictionary", "")], false);
            p.card(y + 35.0, &[("VPN & Device Management", "")], false);
        }
        "about" => {
            p.status();
            p.back("General", "About");
            let y = p.card(100.0, &[("Name", "Sam's iPhone"), ("iOS Version", "26.4.2"), ("Model Name", "iPhone 14 Plus"), ("Model Number", "MQ3T3LL/A"), ("Serial Number", "F2LX9QW7PN")], false);
            p.header("COVERAGE EXPIRED", y + 24.0);
            let y = p.card(y + 38.0, &[("Songs", "0"), ("Videos", "128"), ("Photos", "4,302"), ("Applications", "87"), ("Capacity", "128 GB"), ("Available", "31.72 GB")], false);
            p.card(y + 35.0, &[("Wi-Fi Address", "3C:06:30:1F:A2:9B"), ("Bluetooth", "3C:06:30:22:71:0E"), ("Modem Firmware", "3.40.01")], false);
        }
        "wifi" => {
            p.status();
            p.back("Settings", "Wi-Fi");
            let y = p.card(100.0, &[("Wi-Fi", "on"), ("HomeNet_5G", "")], false);
            p.header("MY NETWORKS", y + 26.0);
            let y = p.card(y + 40.0, &[("Office-Guest", ""), ("iPhone (2)", "")], false);
            p.header("OTHER NETWORKS", y + 26.0);
            let y = p.card(y + 40.0, &[("CafeBlue", ""), ("NETGEAR47", ""), ("xfinitywifi", ""), ("Other...", "")], false);
            p.paragraph("Known networks will be joined automatically. If no known networks are available, you will be notified of available networks.", 32.0, y + 18.0, 13.0, 50, grey);
        }
        "messages" | "mail" => {
            p.status();
            p.text("Edit", 18.0, 66.0, 17.0, false, BLUE, At::Left);
            p.text(if name == "mail" { "Inbox" } else { "Messages" }, 18.0, 108.0, 34.0, true, ink, At::Left);
            let rows = [
                ("Anna Weber", "Yesterday", "Are we still on for dinner tonight?"),
                ("Dad", "10:32 AM", "Call me when you land, please"),
                ("Bank of Elm", "Tuesday", "Your statement is ready to view"),
                ("Lena Ortiz", "Monday", "Sent you the photos from Saturday"),
                ("Delivery", "12/14/26", "Package left at the front door"),
                ("Marcus", "12/11/26", "Haha that was the best one yet"),
                ("+1 (415) 555-0132", "12/9/26", "Running 5 minutes late, sorry!"),
            ];
            for (i, (who, when, what)) in rows.iter().enumerate() {
                let y = 150.0 + 78.0 * i as f32;
                p.rect(16.0, y + 8.0, 45.0, 45.0, 22.5, [142, 142, 147]);
                p.text(who, 74.0, y + 16.0, 17.0, true, ink, At::Left);
                p.text(when, w - 34.0, y + 16.0, 15.0, false, grey, At::Right);
                p.text(what, 74.0, y + 40.0, 15.0, false, grey, At::Left);
                p.rect(74.0, y + 70.0, w - 74.0, 0.34, 0.0, t.line);
            }
        }
        "chat" => {
            p.status();
            p.text("Anna Weber", w / 2.0, 84.0, 13.0, false, ink, At::Center);
            let mut y = 130.0;
            for (me, s) in [(false, "Hey, did you get the tickets?"), (true, "Yes, two for Friday at 7:45 PM"), (false, "Perfect"), (true, "Meet at the north entrance"), (false, "Which gate is that again?"), (true, "Gate 12, next to the museum shop")] {
                let len = s.chars().count() as f32 * 8.6 + 30.0;
                let x = if me { w - 16.0 - len } else { 16.0 };
                let bubble = if me {
                    BLUE
                } else if t.dark {
                    [38, 38, 41]
                } else {
                    [233, 233, 235]
                };
                p.rect(x, y - 18.0, len, 36.0, 17.0, bubble);
                p.text(s, x + 14.0, y, 17.0, false, if me { WHITE } else { ink }, At::Left);
                y += 46.0;
            }
            p.text("Delivered", w - 22.0, y - 14.0, 11.0, true, grey, At::Right);
            p.keyboard();
        }
        "dialog" => {
            draw(p, "general");
            // what is under a sheet is dimmed and not a target
            p.labels.clear();
            for c in &mut p.px {
                *c = c.map(|v| (v as f32 * 0.55) as u8);
            }
            let (x, y) = (w / 2.0 - 135.0, h / 2.0 - 90.0);
            p.rect(x, y, 270.0, 190.0, 14.0, if t.dark { [44, 44, 46] } else { [249, 249, 249] });
            p.text("Turn On Notifications?", w / 2.0, y + 28.0, 17.0, true, ink, At::Center);
            p.text("Banners, sounds and badges can be", w / 2.0, y + 54.0, 13.0, false, ink, At::Center);
            p.text("changed later in Settings.", w / 2.0, y + 72.0, 13.0, false, ink, At::Center);
            for (i, s) in ["Don\u{2019}t Allow", "Allow"].iter().enumerate() {
                let cy = y + 124.0 + 44.0 * i as f32;
                p.rect(x, cy - 22.0, 270.0, 0.34, 0.0, t.line);
                p.text(s, w / 2.0, cy, 17.0, i == 1, BLUE, At::Center);
            }
        }
        "article" => {
            p.status();
            p.text("The Long Way Home", 20.0, 100.0, 28.0, true, ink, At::Left);
            p.text("By Nora Lind  December 3", 20.0, 132.0, 13.0, false, grey, At::Left);
            let s = "The ferry left the harbour just before dawn, carrying eleven passengers and a crate of oranges. Nobody spoke for the first hour. When the wind picked up, the captain slowed the engine and pointed toward a line of white water near the reef. It would take another twenty minutes to go around, he said, and the coffee was free until then. Most of us stayed on deck and watched the birds follow the boat, dropping one by one into the grey sea behind us.";
            let y = p.paragraph(s, 20.0, 170.0, 17.0, 40, ink);
            p.paragraph(s, 20.0, y + 20.0, 13.0, 52, grey);
        }
        "home" => {
            for y in 0..p.h {
                for x in 0..p.w {
                    let (a, b) = (x as f32 / p.w as f32, y as f32 / p.h as f32);
                    p.px[y * p.w + x] = [(30.0 + 90.0 * a) as u8, (60.0 + 60.0 * b) as u8, (120.0 + 80.0 * (1.0 - b)) as u8];
                }
            }
            let names = ["FaceTime", "Calendar", "Photos", "Camera", "Mail", "Notes", "Reminders", "Clock", "News", "App Store", "Podcasts", "Maps", "Health", "Wallet", "Settings", "Weather", "Calculator", "Files", "Translate", "Shortcuts"];
            let step = (w - 40.0) / 4.0;
            for (i, n) in names.iter().enumerate() {
                let (x, y) = (20.0 + step * (i % 4) as f32 + step / 2.0, 90.0 + 96.0 * (i / 4) as f32);
                p.rect(x - 30.0, y, 60.0, 60.0, 14.0, [[250, 250, 250], BLUE, GREEN, [255, 149, 0], [30, 30, 30]][i % 5]);
                p.rect(x - 13.0, y + 17.0, 26.0, 26.0, 13.0, RED);
                p.text(n, x, y + 72.0, 12.0, false, WHITE, At::Center);
            }
        }
        "lock" => {
            p.rect(0.0, 0.0, w, h, 0.0, [38, 52, 70]);
            p.text("Sunday, December 27", w / 2.0, 90.0, 22.0, true, WHITE, At::Center);
            p.text("9:41", w / 2.0, 150.0, 96.0, true, WHITE, At::Center);
            p.rect(10.0, h - 330.0, w - 20.0, 72.0, 20.0, [92, 102, 115]);
            p.text("Calendar", 70.0, h - 308.0, 15.0, true, WHITE, At::Left);
            p.text("Dentist at 3:00 PM", 70.0, h - 284.0, 15.0, false, WHITE, At::Left);
            p.text("15m ago", w - 26.0, h - 308.0, 13.0, false, [200, 205, 212], At::Right);
            p.text("Swipe up to open", w / 2.0, h - 34.0, 15.0, true, WHITE, At::Center);
        }
        "small" => {
            p.status();
            p.back("Back", "Usage");
            let rows = ((h - 180.0) / 32.0) as usize;
            for i in 0..rows.min(18) {
                let y = 110.0 + 32.0 * i as f32;
                let (a, b) = [("Last 24 hours", "3h 12m"), ("Terms of Service", "Learn more"), ("Updated just now", "11 KB/s"), ("Tab bar and captions", "Version 8.41"), ("Signal strength", "-67 dBm"), ("Illustration by J. Hill", "p. 118")][i % 6];
                let size = [11.0, 12.0, 10.0][i / 6];
                p.text(a, 20.0, y, size, false, grey, At::Left);
                p.text(b, w - 20.0, y, size, false, ink, At::Right);
            }
            for (i, s) in ["Library", "For You", "Albums", "Search"].iter().enumerate() {
                p.text(s, w * (i as f32 + 0.5) / 4.0, h - 40.0, 10.0, false, if i == 0 { BLUE } else { grey }, At::Center);
            }
        }
        "code" => {
            p.status();
            p.text("Verification Code", w / 2.0, 180.0, 28.0, true, ink, At::Center);
            p.text("Enter the code sent to +1 (415) 555-0199", w / 2.0, 220.0, 15.0, false, grey, At::Center);
            p.text("482 913", w / 2.0, 290.0, 40.0, false, ink, At::Center);
            p.text("Didn\u{2019}t get a code?", w / 2.0, 350.0, 15.0, false, BLUE, At::Center);
            p.rect(24.0, 400.0, w - 48.0, 50.0, 14.0, BLUE);
            p.text("Continue", w / 2.0, 425.0, 17.0, true, WHITE, At::Center);
            p.rect(24.0, 465.0, w - 48.0, 50.0, 14.0, if t.dark { [44, 44, 46] } else { [229, 229, 234] });
            p.text("Not Now", w / 2.0, 490.0, 17.0, true, ink, At::Center);
            p.keyboard();
        }
        _ => {
            p.status();
            p.text("Today", 18.0, 108.0, 34.0, true, ink, At::Left);
            for (i, (a, b, c)) in [("Pocket Garden", "Grow plants with friends", "Get"), ("Star Atlas", "Name every constellation", "Open"), ("Budget Bee", "Plan your month", "$4.99"), ("Quick Translate", "42 languages offline", "Update"), ("Runner\u{2019}s Log", "Track every mile", "Get"), ("Chess Coach", "Daily puzzles", "Open")].iter().enumerate() {
                let y = 160.0 + 88.0 * i as f32;
                p.rect(18.0, y, 62.0, 62.0, 14.0, [[255, 149, 0], BLUE, GREEN, RED, [88, 86, 214], [90, 200, 250]][i]);
                p.text(a, 94.0, y + 18.0, 17.0, false, ink, At::Left);
                p.text(b, 94.0, y + 42.0, 13.0, false, grey, At::Left);
                p.rect(w - 92.0, y + 15.0, 74.0, 30.0, 15.0, if t.dark { [44, 44, 46] } else { [238, 238, 240] });
                p.text(c, w - 55.0, y + 30.0, 15.0, true, BLUE, At::Center);
            }
        }
    }
}

/// `name` in one theme, font and size: `k` pixels a point.
fn render(name: &str, t: &Theme, f: &Fonts, w: usize, h: usize, k: f32) -> Screen {
    let page = if matches!(name, "messages" | "mail" | "chat" | "article" | "small" | "code" | "store") && !t.dark { t.card } else { t.page };
    let mut p = Page { px: vec![page; w * h], w, h, k, f, t, labels: Vec::new() };
    draw(&mut p, name);
    let (mut labels, px) = (p.labels, p.px);
    // what falls off a short screen isn't there to read
    labels.retain(|l| l.bounds.x >= 0.0 && l.bounds.right() <= w as f32 && l.bounds.bottom() < h as f32 - 2.0);

    // through a video-like encode, for its softness and ringing
    let rgb: Vec<u8> = px.into_iter().flatten().collect();
    let jpg = capture::jpeg::encode(&rgb, w as u32, h as u32, w * 3, capture::color::Rgb::Rgb, 88, capture::jpeg::Subsampling::S420).expect("encode");
    let (rgb, ..) = capture::jpeg::decode(&jpg, capture::color::Rgb::Rgb).expect("decode");
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (mut y, mut u, mut v) = (vec![0; w * h], vec![0; cw * ch], vec![0; cw * ch]);
    for r in 0..h {
        for c in 0..w {
            let i = (r * w + c) * 3;
            let [cr, cg, cb] = [rgb[i] as f32, rgb[i + 1] as f32, rgb[i + 2] as f32];
            y[r * w + c] = (0.299 * cr + 0.587 * cg + 0.114 * cb).round() as u8;
            if r % 2 == 0 && c % 2 == 0 {
                u[r / 2 * cw + c / 2] = (128.0 - 0.1687 * cr - 0.3313 * cg + 0.5 * cb).round().clamp(0.0, 255.0) as u8;
                v[r / 2 * cw + c / 2] = (128.0 + 0.5 * cr - 0.4187 * cg - 0.0813 * cb).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    let mut s = Screen { name: name.into(), w, h, y, u, v, thumb: Vec::new(), id: 0, labels };
    let mut thumb = Vec::new();
    vision::make_thumb(&s.planes(), &mut thumb);
    s.thumb = thumb;
    s
}

/// Every page, light and dark, in two fonts, on phones of three sizes; some of them sideways.
pub fn all() -> Vec<Screen> {
    let fonts = fonts();
    let sizes = [(1284, 2778, 3.0), (1179, 2556, 3.0), (750, 1334, 2.0)];
    let themes = [&LIGHT, &DARK];
    let mut v: Vec<Screen> = Vec::new();
    let mut add = |name: &str, dark: usize, font: usize, (w, h, k): (usize, usize, f32)| {
        let Some(f) = fonts.get(font) else { return };
        let mut s = render(name, themes[dark], f, w, h, k);
        s.name = format!("{name}-{}-{}-{w}x{h}", ["light", "dark"][dark], ["segoe", "arial"][font]);
        s.id = v.len() as u64 + 1;
        v.push(s);
    };
    for (i, name) in PAGES.iter().enumerate() {
        for dark in 0..2 {
            for font in 0..2 {
                add(name, dark, font, sizes[(i + dark + font) % 3]);
            }
        }
    }
    for (i, name) in WIDE.iter().enumerate() {
        let (w, h, k) = sizes[i % 3];
        add(name, i % 2, i / 2 % 2, (h, w, k));
    }
    v
}

/// One page at the full size of the phone the targets are set for.
pub fn one(name: &str, dark: bool) -> Screen {
    render(name, if dark { &DARK } else { &LIGHT }, &fonts()[0], 1284, 2778, 3.0)
}

pub fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(((v.len() as f64 - 1.0) * p).round() as usize).copied().unwrap_or(f64::NAN)
}
