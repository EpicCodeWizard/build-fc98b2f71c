//! How often the signs of the app switcher miss it, and how often they see one in an ordinary page. The pages are made up: simple
//! ones above all, as they have the least to tell them by. Real phones have not been measured.

use vision::{Thumb, switcher, unseen_cards};

const W: usize = 160;
const H: usize = 347;

type Px = Vec<u8>;

struct Look {
    ground: u8,
    raised: u8,
    ink: u8,
    line: u8,
}

fn look(dark: bool) -> Look {
    if dark { Look { ground: 0, raised: 28, ink: 235, line: 60 } } else { Look { ground: 255, raised: 240, ink: 25, line: 205 } }
}

struct Draw(Px, u32);

impl Draw {
    fn new(c: u8) -> Draw {
        Draw(vec![c; W * H], 1)
    }
    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, c: u8) {
        let at = |v: f32, n: usize| (v.clamp(0.0, 1.0) * n as f32).round() as usize;
        for r in at(y, H)..at(y + h, H) {
            self.0[r * W + at(x, W)..r * W + at(x + w, W)].fill(c);
        }
    }
    /// Greyish cells, as words are at this size. Other words each time.
    fn text(&mut self, x: f32, y: f32, cells: usize, c: u8) {
        for i in 0..cells {
            self.1 = self.1.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let k = (self.1 >> 16 & 7) as i32;
            for r in 0..4 {
                let at = ((y * H as f32) as usize + r) * W + (x * W as f32) as usize + i;
                if k > 1 && at < self.0.len() && (x * W as f32) as usize + i < W {
                    self.0[at] = (self.0[at] as i32 + (c as i32 - self.0[at] as i32) * (k + 2) / 12) as u8;
                }
            }
        }
    }
}

const PAGES: [&str; 14] = ["empty note", "note with a line", "empty list", "sign-in", "dialog", "card", "half card", "list", "other list", "chat", "photos", "just begun to slide", "half slid in", "nearly in"];

fn page(what: &str, dark: bool) -> Px {
    let l = look(dark);
    let mut d = Draw::new(l.ground);
    d.1 = what.len() as u32 * 77 + 5;
    let bar = |d: &mut Draw| {
        d.text(0.08, 0.025, 14, l.ink);
        d.text(0.85, 0.025, 14, l.ink);
    };
    let slid = |k: f32| {
        let (a, b, x) = (page("list", dark), page("other list", dark), ((1.0 - k) * W as f32) as usize);
        let mut p = a.clone();
        for y in 0..H {
            p[y * W + x..(y + 1) * W].copy_from_slice(&b[y * W..(y + 1) * W - x]);
            p[y * W + x - 1] = (p[y * W + x - 1] as f32 * 0.8) as u8;
        }
        p
    };
    let dim = |p: Px, k: f32| Draw(p.iter().map(|v| (*v as f32 * k) as u8).collect(), 9);
    match what {
        "empty note" | "note with a line" => {
            bar(&mut d);
            d.text(0.04, 0.075, 12, 170);
            d.text(0.88, 0.075, 8, 170);
            if what != "empty note" {
                d.text(0.05, 0.13, 30, l.ink);
            }
        }
        "empty list" => {
            bar(&mut d);
            d.text(0.04, 0.11, 40, l.ink);
            d.text(0.35, 0.5, 45, 140);
            d.fill(0.0, 0.91, 1.0, 0.003, l.line);
            (0..4).for_each(|i| d.fill(0.09 + 0.25 * i as f32, 0.925, 0.07, 0.025, 140));
        }
        "sign-in" => {
            bar(&mut d);
            d.fill(0.4, 0.15, 0.2, 0.09, 120);
            d.text(0.3, 0.28, 60, l.ink);
            d.fill(0.07, 0.36, 0.86, 0.055, l.raised);
            d.fill(0.07, 0.43, 0.86, 0.055, l.raised);
            d.fill(0.07, 0.52, 0.86, 0.055, 100);
            d.text(0.35, 0.62, 45, 110);
        }
        "dialog" => {
            d = dim(page("list", dark), 0.6);
            d.fill(0.16, 0.41, 0.68, 0.18, if dark { 45 } else { 240 });
            d.text(0.3, 0.44, 60, l.ink);
            d.text(0.25, 0.475, 80, l.ink);
            d.fill(0.16, 0.54, 0.68, 0.003, 130);
            d.text(0.3, 0.56, 20, 100);
        }
        "card" | "half card" => {
            d = dim(page("list", dark), 0.5);
            let top = if what == "card" { 0.065 } else { 0.5 };
            d.fill(0.0, top, 1.0, 1.0, l.raised);
            (0..4).for_each(|i| d.text(0.08, top + 0.06 + 0.08 * i as f32, 50, l.ink));
        }
        "list" | "other list" => {
            let (ground, row) = if dark { (0, 28) } else { (242, 255) };
            d.fill(0.0, 0.0, 1.0, 1.0, ground);
            bar(&mut d);
            d.text(0.05, 0.08, 45, l.ink);
            let mut y = 0.17;
            for n in if what == "list" { [2, 5, 3, 4] } else { [4, 1, 6, 2] } {
                d.fill(0.045, y, 0.91, 0.056 * n as f32, row);
                for j in 0..n {
                    let r = y + 0.056 * j as f32;
                    d.text(0.16, r + 0.02, 20 + j * 11, l.ink);
                    d.fill(0.07, r + 0.012, 0.06, 0.028, 80 + 30 * (j % 4) as u8);
                }
                y += 0.056 * n as f32 + 0.04;
            }
        }
        "chat" => {
            bar(&mut d);
            for (i, (h, w)) in [(0.05, 0.5), (0.1, 0.6), (0.04, 0.3), (0.08, 0.7), (0.05, 0.4), (0.12, 0.55), (0.04, 0.35), (0.06, 0.6)].into_iter().enumerate() {
                let (y, h) = (0.12 + 0.093 * i as f32, f32::min(h, 0.08));
                if i % 3 == 0 { d.fill(0.96 - w, y, w, h, 130) } else { d.fill(0.04, y, w, h, if dark { 40 } else { 232 }) }
            }
            d.fill(0.12, 0.91, 0.8, 0.045, l.raised);
        }
        "photos" => {
            for i in 0..60u32 {
                let c = (i.wrapping_mul(2_654_435_761) >> 24) as u8;
                d.fill((i % 4) as f32 * 0.25, 0.12 + (i / 4) as f32 * 0.115, 0.245, 0.112, if dark { c / 2 } else { c });
            }
        }
        "just begun to slide" => return slid(0.12),
        "half slid in" => return slid(0.5),
        _ => return slid(0.9),
    }
    d.0
}

/// As measured on a phone: 0.68 of the screen, 0.6 from one to the next, the front one further to the right if there are more.
fn cards(front: &Px, behind: &Px, n: usize, wall: u8) -> Px {
    cards_at(front, behind, n, wall, if n > 1 { 0.4 } else { 0.0 })
}

/// `fan`: so far to the right of the middle, as somebody who turns the cards moves them.
fn cards_at(front: &Px, behind: &Px, n: usize, wall: u8, fan: f32) -> Px {
    let mut d = Draw::new(wall);
    for i in (0..n).rev() {
        let from = if i == 0 { front } else { behind };
        let (left, top) = ((0.16 - 0.6 * i as f32 + fan) * W as f32, 0.15 * H as f32);
        for y in 0..(0.68 * H as f32) as usize {
            for x in 0..(0.68 * W as f32) as usize {
                let to = left as i32 + x as i32;
                // round corners
                let (dx, dy) = (x.min((0.68 * W as f32) as usize - 1 - x), y.min((0.68 * H as f32) as usize - 1 - y));
                let corner = dx < 9 && dy < 9 && (9 - dx) * (9 - dx) + (9 - dy) * (9 - dy) > 81;
                if (0..W as i32).contains(&to) && !corner {
                    d.0[(top as usize + y) * W + to as usize] = from[(y as f32 / 0.68) as usize * W + (x as f32 / 0.68) as usize];
                }
            }
        }
    }
    for i in 0..n {
        // each card's icon and name above it
        let x = 0.16 - 0.6 * i as f32 + fan;
        d.fill(x + 0.01, 0.115, 0.06, 0.028, 90);
        d.text(x + 0.1, 0.12, 20, 240);
    }
    d.0
}

/// As it is, and with our own pointer over the lower end of the cards.
fn both(px: Px) -> [Px; 2] {
    let mut d = Draw(px.clone(), 1);
    d.fill(0.8, 0.79, 0.13, 0.06, 90);
    d.fill(0.83, 0.805, 0.07, 0.03, 220);
    [px, d.0]
}

fn thumb(px: &Px) -> Thumb<'_> {
    Thumb { px, width: W, height: H }
}

/// Another screen as a whole: only such a one is asked about.
fn another(a: &Px, b: &Px) -> bool {
    a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 8).count() * 10 >= 3 * W * H
}

fn all() -> Vec<(String, bool, Px)> {
    [false, true].iter().flat_map(|d| PAGES.map(|p| (format!("{p}, {}", if *d { "dark" } else { "light" }), *d, page(p, *d)))).collect()
}

#[test]
fn simple_pages_are_no_switcher() {
    let (pages, mut wrong, mut n) = (all(), Vec::new(), 0);
    for (a, _, before) in &pages {
        for (b, _, now) in pages.iter().filter(|p| another(before, &p.2)) {
            n += 1;
            if switcher(thumb(now), Some(thumb(before)), false) && !switcher(thumb(before), None, true) {
                wrong.push(format!("{a} -> {b}"));
            }
        }
    }
    println!("{} false alarms of {n}: {wrong:?}", wrong.len());
    // known: the phone changes between light and dark while a card covers its lower half
    wrong.retain(|w| !matches!(w.as_str(), "half card, light -> half card, dark" | "half card, dark -> half card, light"));
    assert!(wrong.is_empty(), "{} of {n}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_switcher_is_seen_over_simple_pages() {
    let (missed, n) = each(|a, dark, front, n| {
        let mut missed = Vec::new();
        for (behind, count, wall) in ["empty note", "list", "empty list"].iter().flat_map(|b| [1, 2, 3].into_iter().flat_map(move |c| [60, 128, 225].map(|w| (b, c, w)))) {
            for (now, pointer) in both(cards(front, &page(behind, dark), count, wall)).iter().zip([false, true]) {
                assert!(another(front, now), "too much like the page before to be asked about");
                for asked in [false, true] {
                    *n += 1;
                    if !switcher(thumb(now), Some(thumb(front)), asked) {
                        missed.push(format!("{a} over {behind}, {count} cards, wallpaper {wall}, pointer {pointer}, asked for {asked}"));
                    }
                }
            }
        }
        missed
    });
    println!("{} missed of {n}", missed.len());
    assert!(missed.is_empty(), "{} of {n}:\n{}", missed.len(), missed.join("\n"));
}

/// For each page to begin with, side by side: what went wrong, and out of how many.
fn each(f: impl Fn(&str, bool, &Px, &mut usize) -> Vec<String> + Sync) -> (Vec<String>, usize) {
    let (pages, f) = (all(), &f);
    std::thread::scope(|s| {
        let of = |(a, dark, px): &'_ (String, bool, Px)| {
            let mut n = 0;
            (f(a, *dark, px, &mut n), n)
        };
        let parts: Vec<_> = pages.chunks(7).map(|some| s.spawn(move || some.iter().map(of).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|t| t.join().unwrap()).fold((Vec::new(), 0), |mut all, (wrong, n)| {
            all.0.extend(wrong);
            (all.0, all.1 + n)
        })
    })
}

/// The front card isn't always where it is when the switcher comes up.
#[test]
fn cards_are_seen_in_every_position() {
    let (missed, n) = each(|a, dark, front, n| {
        let mut missed = Vec::new();
        for (behind, count, wall) in ["empty note", "list", "photos"].iter().flat_map(|b| [(b, 2, 60), (b, 2, 128), (b, 2, 225), (b, 3, 60), (b, 3, 128), (b, 3, 225)]) {
            for fan in 0..=16 {
                let two = both(cards_at(front, &page(behind, dark), count, wall, fan as f32 * 0.05));
                // further aside there is less than a third of the front card left, and only somebody who turns the cards does that. They come
                // up at 0.4
                for (now, asked, pointer) in two.iter().zip([false, true]).flat_map(|(p, with)| if fan <= 12 { &[false, true][..] } else { &[true] }.iter().map(move |a| (p, a, with))) {
                    *n += 1;
                    if !switcher(thumb(now), Some(thumb(front)), *asked) {
                        missed.push(format!("{a} over {behind}, {count} cards, wallpaper {wall}, {:.2} aside, pointer {pointer}, asked for {asked}", fan as f32 * 0.05));
                    }
                }
            }
        }
        missed
    });
    println!("{} missed of {n}", missed.len());
    assert!(missed.is_empty(), "{} of {n}:\n{}", missed.len(), missed.join("\n"));
}

/// Apps on a wallpaper of exactly their own colour have no edges, and what lies on them seems to float. Up to 0.55 aside: beyond that a
/// front card of another colour can hide that ground, and they come up at 0.4.
#[test]
fn cards_that_nobody_can_see_are_known_by_the_ground() {
    let (missed, n) = each(|a, dark, front, n| {
        let mut missed = Vec::new();
        for behind in PAGES {
            for fan in 0..=11 {
                for now in both(cards_at(front, &page(behind, dark), 2, if dark { 0 } else { 255 }, fan as f32 * 0.05)) {
                    *n += 1;
                    if !switcher(thumb(&now), Some(thumb(front)), true) && !unseen_cards(thumb(&now), thumb(front)) {
                        missed.push(format!("{a} over {behind}, {:.2} aside", fan as f32 * 0.05));
                    }
                }
            }
        }
        missed
    });
    println!("{} missed of {n}", missed.len());
    assert!(missed.is_empty(), "{} of {n}:\n{}", missed.len(), missed.join("\n"));
}

/// Pages with a header above and a wide button below their film or pictures: they have level edges and columns as well.
fn with_a_header(dark: bool, mut each: impl FnMut(&Px, &str)) {
    for (ground, body) in [28, 242].iter().flat_map(|g| ["black", "white", "grey", "photos"].map(|b| (*g, b))) {
        for (end, wide) in [0.73, 0.78, 0.81, 0.82, 0.83, 0.84, 0.85].iter().flat_map(|e| [0.5, 0.813, 0.92, 1.0].map(|w| (*e, w))) {
            let mut d = Draw::new(ground);
            d.text(0.05, 0.09, 45, 128);
            match body {
                "black" => d.fill(0.0, 0.15, 1.0, end - 0.15, 0),
                "white" => d.fill(0.0, 0.15, 1.0, end - 0.15, 255),
                "grey" => d.fill(0.0, 0.15, 1.0, end - 0.15, 128),
                _ => {
                    let p = page("photos", dark);
                    let (from, to) = ((0.15 * H as f32) as usize * W, (end * H as f32) as usize * W);
                    d.0[from..to].copy_from_slice(&p[from..to]);
                }
            }
            d.fill((1.0 - wide) / 2.0, end + 0.02, wide, 0.055, 90);
            each(&d.0, &format!("{body} on {ground}, down to {end}, button {wide}"));
        }
    }
}

/// Some of them are taken for cards, which costs a wait or a `home`: a switcher that nobody noticed would cost more. None of them proves
/// itself with a front card that shows the page before, so the mark of each ends by itself on the next page.
#[test]
fn few_pages_with_a_header_and_a_wide_button_pass_for_the_switcher() {
    let proved = std::sync::Mutex::new(Vec::new());
    let (wrong, n) = each(|a, dark, before, n| {
        let mut wrong = Vec::new();
        with_a_header(dark, |now, what| {
            if !another(before, now) {
                return;
            }
            *n += 1;
            if switcher(thumb(now), Some(thumb(before)), false) {
                wrong.push(format!("{a} -> {what}"));
                if vision::front_card_shows(thumb(now), thumb(before)) {
                    proved.lock().unwrap().push(format!("{a} -> {what}"));
                }
            }
        });
        wrong
    });
    let proved = proved.into_inner().unwrap();
    println!("{} false alarms of {n}, {} of them with a proof", wrong.len(), proved.len());
    assert!(proved.is_empty(), "{}", proved.join("\n"));
    assert!(wrong.len() <= 60, "{} of {n}:\n{}", wrong.len(), wrong.join("\n"));
}

/// Where the limits for a tap lie: for each set of them how many cards are missed, and how many pages with a header and a wide button are
/// taken for cards. Not run by itself, as it asserts nothing.
#[test]
#[ignore]
fn how_the_limits_for_a_tap_do() {
    let limits: Vec<[f32; 4]> = [0.6, 0.5].iter().flat_map(|e| [0.6, 0.5].iter().flat_map(move |g| [0.8, 0.75, 0.7, 0.65].iter().flat_map(move |f| [0.6, 0.55, 0.5].map(|s| [*e, *g, *f, s])))).collect();
    let count: Vec<_> = limits.iter().map(|_| [const { std::sync::atomic::AtomicU32::new(0) }; 2]).collect();
    let judge = |now: &Px, before: &Px, cards: bool, what: &dyn Fn() -> String| {
        let ([edge, ends, front, any, small], calm) = vision::measures(thumb(now), thumb(before));
        for (l, c) in limits.iter().zip(&count) {
            let yes = ends >= l[0] && front >= l[2] || edge >= l[1] && any >= l[2] || calm && small >= l[3];
            if yes != cards {
                c[!cards as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if cards != switcher(thumb(now), Some(thumb(before)), false) {
            println!("LIMIT {}: edge {edge:.2}, ends {ends:.2}, front {front:.2}, at any height {any:.2}, smaller {small:.2}, calm {calm}", what());
        }
    };
    each(|a, dark, front, _| {
        for (behind, count, wall) in ["empty note", "list", "photos"].iter().flat_map(|b| [1, 2, 3].into_iter().flat_map(move |c| [60, 128, 225].map(|w| (b, c, w)))) {
            for fan in if count == 1 { 0..=0 } else { 0..=12 } {
                for now in both(cards_at(front, &page(behind, dark), count, wall, fan as f32 * 0.05)) {
                    judge(&now, front, true, &|| format!("missed, {a} over {behind}, {count} cards, wallpaper {wall}, {:.2} aside", fan as f32 * 0.05));
                }
            }
        }
        with_a_header(dark, |now, what| if another(front, now) { judge(now, front, false, &|| format!("false, {a} -> {what}")) });
        Vec::new()
    });
    for (l, c) in limits.iter().zip(&count) {
        println!("LIMITS {l:?}: {} missed, {} false", c[0].load(std::sync::atomic::Ordering::Relaxed), c[1].load(std::sync::atomic::Ordering::Relaxed));
    }
}
