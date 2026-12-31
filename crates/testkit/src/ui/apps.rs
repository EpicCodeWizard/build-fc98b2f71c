//! The pages of the apps, those of our probe app among them.

use super::*;

/// The bar of those pages under the segments, and the large title under it.
const NAV_BAR: f32 = 44.0;

const NAV_TITLE: f32 = 52.0;

/// The segments of our probe app.
pub(super) const TABS: [&str; 9] = ["1Tap", "2Scr", "3Key", "4Txt", "5Pag", "6Drg", "7Btn", "8Nav", "9Reel"];

/// What the page in the probe's last segment lists, and what each of those leads to. The third page has switches.
const FRUIT: [&str; 40] = [
    "Apple", "Apricot", "Avocado", "Banana", "Blackberry", "Blueberry", "Cherry", "Coconut", "Cranberry", "Date", "Elderberry", "Fig", "Gooseberry", "Grape", "Grapefruit", "Guava", "Kiwi", "Kumquat", "Lemon", "Lime", "Lychee",
    "Mandarin", "Mango", "Melon", "Mulberry", "Nectarine", "Orange", "Papaya", "Peach", "Pear", "Persimmon", "Pineapple", "Plum", "Pomegranate", "Quince", "Raspberry", "Redcurrant", "Strawberry", "Tangerine", "Watermelon",
];

const ABOUT: [&str; 6] = ["Colour", "Harvest", "Storage", "Recipes", "Origin", "Season"];

/// Row numbers, as text that lives long enough.
const DIGITS: [&str; 400] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63", "64", "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96", "97", "98", "99", "100", "101", "102", "103", "104", "105", "106", "107", "108", "109", "110", "111", "112", "113", "114", "115", "116", "117", "118", "119", "120", "121", "122", "123", "124", "125", "126", "127", "128", "129", "130", "131", "132", "133", "134", "135", "136", "137", "138", "139", "140", "141", "142", "143", "144", "145", "146", "147", "148", "149", "150", "151", "152", "153", "154", "155", "156", "157", "158", "159", "160", "161", "162", "163", "164", "165", "166", "167", "168", "169", "170", "171", "172", "173", "174", "175", "176", "177", "178", "179", "180", "181", "182", "183", "184", "185", "186", "187", "188", "189", "190", "191", "192", "193", "194", "195", "196", "197", "198", "199", "200", "201", "202", "203", "204", "205", "206", "207", "208", "209", "210", "211", "212", "213", "214", "215", "216", "217", "218", "219", "220", "221", "222", "223", "224", "225", "226", "227", "228", "229", "230", "231", "232", "233", "234", "235", "236", "237", "238", "239", "240", "241", "242", "243", "244", "245", "246", "247", "248", "249", "250", "251", "252", "253", "254", "255", "256", "257", "258", "259", "260", "261", "262", "263", "264", "265", "266", "267", "268", "269", "270", "271", "272", "273", "274", "275", "276", "277", "278", "279", "280", "281", "282", "283", "284", "285", "286", "287", "288", "289", "290", "291", "292", "293", "294", "295", "296", "297", "298", "299", "300", "301", "302", "303", "304", "305", "306", "307", "308", "309", "310", "311", "312", "313", "314", "315", "316", "317", "318", "319", "320", "321", "322", "323", "324", "325", "326", "327", "328", "329", "330", "331", "332", "333", "334", "335", "336", "337", "338", "339", "340", "341", "342", "343", "344", "345", "346", "347", "348", "349", "350", "351", "352", "353", "354", "355", "356", "357", "358", "359", "360", "361", "362", "363", "364", "365", "366", "367", "368", "369", "370", "371", "372", "373", "374", "375", "376", "377", "378", "379", "380", "381", "382", "383", "384", "385", "386", "387", "388", "389", "390", "391", "392", "393", "394", "395", "396", "397", "398", "399"];

const NUMBERS: [&str; 4] = ["Row", "Line", "Item", "Entry"];

fn switches(page: &str) -> Vec<Row> {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let all = NAMES.get_or_init(|| ABOUT.iter().flat_map(|a| (1..=24).map(move |i| format!("{a} {i}"))).collect());
    let i = ABOUT.iter().position(|a| *a == page).unwrap_or(0);
    all[i * 24..][..24].iter().map(|s| Row::Toggle(s)).collect()
}

enum Row {
    Link(&'static str, &'static str),
    Info(&'static str, String),
    /// Small and grey, with an arrow the reader doesn't read.
    Crumbs(&'static [&'static str]),
    Toggle(&'static str),
    Button(&'static str),
}

fn rows(page: &str) -> Vec<Row> {
    use Row::*;
    let links = |v: &[&'static str]| v.iter().map(|l| Link(l, "")).collect::<Vec<_>>();
    match page {
        "Settings" => {
            let mut v = vec![Toggle("Airplane Mode"), Link("Wi-Fi", "Home Network"), Link("Bluetooth", "On")];
            v.extend(links(&["Cellular", "Personal Hotspot", "Battery", "General", "Accessibility", "Camera", "Control Center", "Display & Brightness", "Home Screen", "Search", "Siri", "StandBy", "Wallpaper", "Notifications", "Sounds & Haptics", "Focus", "Screen Time", "Emergency SOS", "Privacy & Security", "Game Center", "iCloud", "Wallet", "Developer Notes"]));
            v
        }
        "General" => links(&["About", "Software Update", "AirDrop", "AirPlay", "Picture in Picture", "CarPlay", "iPhone Storage", "Background App Refresh", "Date & Time", "Keyboard", "Fonts", "Language & Region", "Dictionary", "VPN", "Legal", "Transfer or Reset", "Shut Down"]),
        "About" => vec![Info("Name", "Test Phone".into()), Info("iOS Version", "26.4.2".into()), Info("Model Name", "iPhone 14 Plus".into()), Info("Serial Number", "F2LX8K3QTR".into()), Info("Songs", "0".into())],
        "Keyboard" => links(&["Keyboards", "Hardware Keyboard", "Text Replacement", "One-Handed Keyboard"]),
        "Privacy & Security" => links(&["Location Services", "Tracking", "Contacts", "Calendars", "Reminders", "Photos"]),
        "Accessibility" => links(&["VoiceOver", "Zoom", "Touch", "Keyboards"]),
        "Touch" => links(&["AssistiveTouch", "Haptic Touch"]),
        "AssistiveTouch" => vec![Toggle("AssistiveTouch")],
        "Switches" => ["Amber", "Birch", "Cedar", "Dune", "Ember", "Fjord", "Grove", "Harbor", "Island", "Jungle", "Kettle", "Lagoon", "Meadow", "Nectar", "Orchid", "Pebble", "Quartz", "Ravine", "Saddle", "Tundra", "Umbra", "Valley", "Willow", "Yonder", "Zephyr"].map(Toggle).into(),
        "Search" => vec![Link("VPN", ""), Crumbs(&["General", "VPN & Device Management"]), Link("Keyboards", ""), Link("General", "")],
        "Developer Notes" => vec![Button("Count"), Info("Twin", "one".into()), Info("Twin", "two".into())],
        "2Scr" => (0..400).map(|i| Info(DIGITS[i], String::new())).collect(),
        "8Nav" => FRUIT.iter().enumerate().map(|(i, f)| Link(f, if i % 3 == 0 { DIGITS[i + 1] } else { "" })).collect(),
        p if FRUIT.contains(&p) => links(&ABOUT),
        p if ABOUT.contains(&p) => switches(p),
        "Carousel" => (0..80).map(|i| Info(NUMBERS[i % NUMBERS.len()], i.to_string())).collect(),
        "Search Results" => links(&["First Result", "Second Result", "Third Result"]),
        p => vec![Info("Nothing here", p.len().to_string())],
    }
}

impl Ui {
    pub fn open_app(&mut self, name: &str) {
        // a page or an offer with the name of the app that was asked for
        let name = self.opens_instead.unwrap_or(name);
        let Some((app, _)) = APPS.iter().find(|a| a.0 == name) else { return };
        self.from_spotlight = self.place == Place::Spotlight;
        if !self.recent.contains(app) {
            *self.started.entry(app).or_default() += 1;
        }
        if self.keep_twin_cards {
            self.recent.truncate(3);
        } else {
            self.recent.retain(|r| r != app);
            self.recent.insert(0, app);
        }
        self.place = Place::App(app.to_string());
        // Settings comes back where it was left, as on a real phone
        if self.stack.first() != Some(app) {
            self.stack = vec![app];
        }
        self.focused = false;
        self.opened_at = self.now;
        self.begin(Move::Open);
    }

    pub(super) fn row(&self) -> f32 {
        ROW * self.text_scale
    }

    pub(super) fn scroll_end(&self, page: &str) -> f64 {
        let above = match page {
            "2Scr" | "Carousel" => STRIP,
            _ if self.in_nav() => NAV_BAR + NAV_TITLE,
            _ => 0.0,
        };
        (rows(page).len() as f32 * self.row() + LIST_TOP + above + 40.0 - self.size().1).max(0.0) as f64
    }

    /// One of the pages under the probe's last segment.
    pub fn in_nav(&self) -> bool {
        self.stack.first() == Some(&"InputProbe") && self.stack.get(1) == Some(&"8Nav")
    }

    pub(super) fn draw_app(&self, s: &mut Scene) {
        let slide = self.anim.filter(|a| a.1 == Move::Push).map_or(1.0, |(t, m)| ((self.now - t) / m.secs()) as f32);
        let mark = (s.ops.len(), s.texts.len(), s.hits.len());
        self.draw_page(s, self.stack.last().copied().unwrap_or("Settings"), self.stack.len());
        if self.lined.is_some() && self.lined == self.stack.last().copied() {
            let (w, h) = self.size();
            s.fill(Rect::new(0.0, h - 126.0, w, 24.0), 0.0, INK);
        }
        if self.sheet > 0.0 {
            // the page behind it gets darker, and its status bar stays
            let ((w, h), up) = (self.size(), self.sheet.min(1.0));
            s.ops.push(Op::Fill { r: Rect::new(0.0, 0.0, w, h), radius: 0.0, c: INK, a: 0.25 * up });
            let r = Rect::new(0.0, h - (h - 58.0) * up, w, h);
            s.cover(r);
            s.fill(r, 12.0, WHITE);
            s.text(20.0, r.y + 36.0, 17.0, BLUE, false, "Cancel");
            s.centred(w / 2.0, r.y + 36.0, 17.0, INK, true, "New Entry");
            s.hits.push((r, Act::Nothing));
        }
        let ease = 1.0 - (1.0 - slide.clamp(0.0, 1.0)).powi(2);
        if ease < 1.0 {
            let bar = s.texts[mark.1..].iter().any(|t| t.0 == self.clock);
            s.shift(mark, self.size().0 * (1.0 - ease));
            // An assumption, not measured on a phone: the status bar doesn't move along with a page
            if bar {
                let top = Rect::new(0.0, 0.0, self.size().0, 46.0);
                s.cover(top);
                s.fill(top, 0.0, BG);
                self.status_bar(s, INK);
            }
        }
    }

    pub(super) fn draw_page(&self, s: &mut Scene, page: &'static str, depth: usize) {
        let (w, h) = self.size();
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, BG);
        if let Some(p) = self.page.as_ref().filter(|_| self.stack.first() == Some(&"InputProbe") && page == "InputProbe") {
            return p.draw(s, (w, h), self.now);
        }
        match page {
            "Notes" => {
                let r = Rect::new(16.0, LIST_TOP, w - 32.0, h - 320.0);
                s.fill(r, 10.0, WHITE);
                s.hits.push((r, Act::Focus));
                for (i, l) in wrap(&self.note, 17.0, w - 60.0).iter().enumerate() {
                    s.text(28.0, LIST_TOP + 30.0 + i as f32 * 26.0, 17.0, INK, false, l);
                }
                if self.note.is_empty() && !self.focused {
                    s.text(28.0, LIST_TOP + 30.0, 17.0, GREY, false, "Tap to write");
                }
                // a blinking caret: small motion that must not count as change
                if self.focused && ((self.now * 2.0) as u64).is_multiple_of(2) {
                    s.fill(Rect::new(22.0, LIST_TOP + 14.0, 2.0, 20.0), 0.0, BLUE);
                }
            }
            "Film" => {
                let k = (self.now * 9.0) as usize;
                for i in 0..24 {
                    let on = (i * 7 + k * 5) % 11 < 5;
                    s.fill(Rect::new((i % 4) as f32 * w / 4.0, 110.0 + (i / 4) as f32 * 110.0, w / 4.0, 110.0), 0.0, if on { INK } else { GREY });
                }
            }
            "InputProbe" | "1Tap" | "3Key" | "5Pag" | "6Drg" | "7Btn" | "9Reel" => {
                s.centred(w / 2.0, h / 2.0, 17.0, INK, false, if page == "3Key" { "press keys" } else { "nothing to see" });
            }
            "4Txt" => {
                for (i, l) in wrap(&self.note, 17.0, w - 60.0).iter().enumerate() {
                    s.text(28.0, LIST_TOP + 80.0 + i as f32 * 26.0, 17.0, INK, false, l);
                }
                s.text(28.0, LIST_TOP + 40.0, 17.0, INK, false, "The quick brown fox");
            }
            "Carousel" | "2Scr" => {
                // a list of numbers under a strip of numbers that goes sideways, as in our probe app
                self.draw_rows(s, page, STRIP);
                s.cover(Rect::new(0.0, 0.0, w, LIST_TOP + STRIP));
                s.fill(Rect::new(0.0, 0.0, w, LIST_TOP + STRIP), 0.0, BG);
                for i in 0..60 {
                    let x = i as f32 * TILE - self.strip.0 as f32;
                    if x > -TILE && x < w {
                        s.fill(Rect::new(x, LIST_TOP, TILE, STRIP), 0.0, if i % 2 == 0 { WHITE } else { LINE });
                        // cut off at the edges, it is not read
                        if self.strip_of_pictures {
                            s.fill(Rect::new(x + 20.0, LIST_TOP + 14.0, 30.0 + (i * 17 % 60) as f32, 60.0), 8.0, if i % 3 == 0 { BLUE } else { INK });
                        } else if x > -40.0 && x + 100.0 < w {
                            s.text(x + 50.0, LIST_TOP + 56.0, 34.0, INK, true, &if page == "Carousel" { format!("T{i}") } else { i.to_string() });
                        }
                    }
                }
            }
            "Safari" => {
                s.text(24.0, 150.0, 17.0, INK, false, self.url.as_deref().unwrap_or("Start Page"));
                self.draw_rows(s, "Search Results", 60.0);
            }
            "Software Update" if self.now < self.loading_until => {
                s.centred(w / 2.0, h / 2.0 + 40.0, 16.0, GREY, false, "Checking for Update...");
                s.ops.push(Op::Spinner { x: w / 2.0, y: h / 2.0, phase: (self.now * 12.0) as u8 });
            }
            "Software Update" => {
                s.centred(w / 2.0, h / 2.0 - 20.0, 22.0, INK, true, "iOS 26.4.2");
                s.centred(w / 2.0, h / 2.0 + 20.0, 16.0, GREY, false, "Your iPhone is up to date");
            }
            _ if self.in_nav() => {
                let off = self.scroll.get(page).map_or(0.0, |p| p.0) as f32;
                let title = if page == "8Nav" { "Orchard" } else { page };
                self.draw_rows(s, page, NAV_BAR + NAV_TITLE);
                s.text(20.0, LIST_TOP + NAV_BAR + 36.0 - off, 32.0, INK, true, title);
                let bar = Rect::new(0.0, 0.0, w, LIST_TOP + NAV_BAR);
                s.cover(bar);
                s.fill(bar, 0.0, BG);
                s.hits.push((bar, Act::Nothing));
                if off >= NAV_TITLE {
                    s.centred(w / 2.0, LIST_TOP + 28.0, 17.0, INK, true, title);
                }
                if depth > 2 {
                    s.fill(Rect::new(12.0, LIST_TOP + 6.0, 32.0, 32.0), 16.0, WHITE);
                    s.text(23.0, LIST_TOP + 28.0, 18.0, BLUE, true, "<");
                    s.texts.pop();
                    s.hits.push((Rect::new(0.0, LIST_TOP, 70.0, NAV_BAR), Act::Back));
                }
            }
            // every app looks like itself, some of them dark
            "Mail" | "Weather" | "Clock" | "Bank" | "Buddy" | "Photos" | "Calendar" => {
                self.draw_rows(s, page, 0.0);
                let n = page.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                let dark = matches!(page, "Clock" | "Weather" | "Bank");
                s.fill(Rect::new(0.0, 200.0, w, h - 200.0), 0.0, if dark { Rgb(18, 18, 20) } else { WHITE });
                for i in 0..24u32 {
                    let k = (n.wrapping_add(i * 97).wrapping_mul(2_654_435_761) >> 24) as u8;
                    let c = if dark { Rgb(k / 4, k / 4, k / 3) } else { Rgb(k, 255 - k / 2, k / 2 + 90) };
                    s.fill(Rect::new((i % 4) as f32 * w / 4.0 + 6.0, 210.0 + (i / 4) as f32 * 76.0, w / 4.0 - 12.0, 64.0), 10.0, c);
                }
                s.text(24.0, 700.0, 17.0, if dark { WHITE } else { INK }, false, &format!("This is {page}"));
            }
            _ => self.draw_rows(s, page, 0.0),
        }
        // stays for a moment after the list stopped, then fades
        if self.bar > 0.05 {
            let at = self.scroll.get(page).map_or(0.0, |p| p.0) / self.scroll_end(page).max(1.0);
            let top = 110.0 + at as f32 * (h - 420.0).max(10.0);
            s.ops.push(Op::Fill { r: Rect::new(w - 5.0, top, 3.0, (h * 0.3).min(260.0)), radius: 1.5, c: Rgb(120, 120, 125), a: self.bar.min(1.0) as f32 });
        }
        if self.stack.first() == Some(&"InputProbe") && (page == "InputProbe" || TABS.contains(&page) || self.in_nav()) {
            // its own header, without a title or a way back
            s.cover(Rect::new(0.0, 0.0, w, LIST_TOP));
            s.fill(Rect::new(0.0, 0.0, w, LIST_TOP), 0.0, BG);
            for (i, t) in TABS.iter().enumerate() {
                let one = (w - 16.0) / TABS.len() as f32;
                let r = Rect::new(8.0 + i as f32 * one, 66.0, one, 34.0);
                s.fill(r, 6.0, if self.stack.get(1) == Some(t) { WHITE } else { LINE });
                s.centred(r.centre().0, 88.0, 11.0, INK, false, t);
                s.hits.push((r, Act::Tab(t)));
            }
            return;
        }
        // the bar floats over the list
        let bar = Rect::new(0.0, 0.0, w, 96.0);
        s.cover(bar);
        s.fill(bar, 0.0, BG);
        self.status_bar(s, INK);
        s.centred(w / 2.0, 80.0, 18.0, INK, true, page);
        // it takes the taps for itself, not the rows below it
        s.hits.push((bar, Act::Nothing));
        if depth > 1 {
            s.fill(Rect::new(12.0, 58.0, 32.0, 32.0), 16.0, WHITE);
            s.text(23.0, 80.0, 18.0, BLUE, true, "<");
            s.texts.pop();
            s.hits.push((Rect::new(0.0, 48.0, 70.0, 48.0), Act::Back));
        }
    }

    pub(super) fn draw_rows(&self, s: &mut Scene, page: &'static str, dy: f32) {
        let (w, h) = self.size();
        let (row_h, k) = (self.row(), self.text_scale);
        let off = self.scroll.get(page).map_or(0.0, |p| p.0) as f32;
        for (i, row) in rows(page).iter().enumerate() {
            let r = Rect::new(16.0, LIST_TOP + dy + i as f32 * row_h - off, w - 32.0, row_h);
            if r.y > h || r.y + r.h < 60.0 {
                continue;
            }
            s.fill(r, 0.0, WHITE);
            s.fill(Rect::new(r.x + 14.0, r.y + row_h - 1.0, r.w - 14.0, 1.0), 0.0, LINE);
            let base = r.y + 32.0 * k;
            let right = |s: &mut Scene, t: &str| s.text(r.x + r.w - 34.0 - text_width(t, 16.0, false), base, 16.0, GREY, false, t);
            match row {
                _ if self.open_row.is_some_and(|o| (o.y - r.y).abs() < 1.0) => {
                    s.fill(Rect::new(r.x + r.w - 80.0, r.y, 80.0, r.h), 0.0, Rgb(255, 59, 48));
                    s.text(r.x + r.w - 68.0, base, 17.0, WHITE, false, "Delete");
                }
                Row::Link(l, v) => {
                    s.text(r.x + 16.0, base, 17.0 * k, INK, false, l);
                    right(s, v);
                    s.fill(Rect::new(r.x + r.w - 20.0, r.y + 22.0, 7.0, 8.0), 2.0, LINE);
                    s.hits.push((r, Act::Push(l)));
                }
                Row::Info(l, v) => {
                    s.text(r.x + 16.0, base, 17.0 * k, INK, false, l);
                    right(s, v);
                }
                Row::Crumbs(v) => {
                    let mut x = r.x + 16.0;
                    for (i, c) in v.iter().enumerate() {
                        if i > 0 {
                            s.fill(Rect::new(x - 13.0, base - 26.0, 8.0, 2.0), 0.0, GREY);
                        }
                        // up at the row it belongs to
                        s.text(x, base - 22.0, 12.0, GREY, false, c);
                        x += text_width(c, 12.0, false) + 18.0;
                    }
                }
                Row::Toggle(l) => {
                    s.text(r.x + 16.0, base, 17.0 * k, INK, false, l);
                    let on = self.on.contains(*l) || *l == "AssistiveTouch" && self.assistive;
                    let t = Rect::new(r.x + r.w - 66.0, r.y + 11.0, 50.0, 30.0);
                    s.fill(t, 15.0, if on { Rgb(52, 199, 89) } else { Rgb(228, 228, 232) });
                    s.fill(Rect::new(if on { t.x + 22.0 } else { t.x + 2.0 }, t.y + 2.0, 26.0, 26.0), 13.0, WHITE);
                    // the name beside a real switch does nothing
                    s.hits.push((if self.in_nav() { t } else { r }, Act::Toggle(l.to_string())));
                }
                Row::Button(l) => {
                    s.text(r.x + 16.0, base, 17.0 * k, BLUE, false, l);
                    right(s, &self.counts.get(*l).copied().unwrap_or(0).to_string());
                    s.hits.push((r, Act::Count(l.to_string())));
                }
            }
        }
    }
}
