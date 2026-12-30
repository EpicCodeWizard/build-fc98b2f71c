//! A long page as one picture, put together from the screens that `read` goes through. How far the page moved is the
//! joiner's word, and the pixels have to agree with it: where they don't, the picture ends. What doesn't join can be
//! another screen altogether, such as the app switcher that the user has just opened, and never gets into the file.

use vision::Rect;

use crate::compare::Photo;

/// Higher pictures are more than many programs open.
const HIGH: usize = 30_000;
/// The joiner is right within this, in points.
const OFF: f32 = 3.0;
/// Bars of glass shine beyond their edge.
const SHINE: f32 = 10.0;
/// Under the upper bar the heading of a section can stick: it stands still while its rows go by.
const HEADING: f32 = 40.0;
/// So much of the page has to be in both screens.
const BOTH: f32 = 24.0;
/// AssistiveTouch's button rests within this of a side.
const SIDE: f32 = 80.0;

/// One screen at rest. All along the way of reading: upwards, the page stands on its head.
struct Screen {
    photo: Photo,
    luma: Vec<u8>,
    /// Where the joiner has it, and where the pixels have it.
    said: f32,
    at: i64,
    /// Our pointer and AssistiveTouch's button.
    hidden: Vec<Rect>,
    /// Lines of text, from and to.
    text: Vec<(f32, f32)>,
}

impl Screen {
    fn hides(&self, x: usize, y: usize) -> bool {
        self.hidden.iter().any(|r| r.contains((x as f32, y as f32)))
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.photo.px[y * self.photo.w * 3..][..self.photo.w * 3]
    }
}

pub struct Long {
    up: bool,
    pt: f32,
    /// Where one screen ends is where the next one goes on: up to here the picture is made.
    done: i64,
    px: Vec<u8>,
    /// The row of the page that `px` begins with.
    first: i64,
    /// Rows, from and to, under a button in all screens so far.
    holes: Vec<(i64, usize, usize)>,
    /// Which rows, from and to, came from a screen that stood where.
    parts: Vec<(i64, i64, i64)>,
    /// AssistiveTouch's button, which can be recognised only after some screens.
    button: Option<Rect>,
    out: Vec<Photo>,
    old: Option<Screen>,
    last: Option<Screen>,
    /// A step back from the last one, which shows what lies under a button there.
    aside: Option<Screen>,
    zone: (f32, f32),
    part: u32,
    /// A screen came that nothing proves to be the same page. It and all after it are left out.
    pub torn: bool,
    /// What lies over the page is in the picture somewhere.
    pub covered: bool,
}

fn flip(p: &mut Photo) {
    let n = p.w * 3;
    for y in 0..p.h / 2 {
        let (a, b) = p.px.split_at_mut((p.h - 1 - y) * n);
        a[y * n..][..n].swap_with_slice(&mut b[..n]);
    }
}

impl Long {
    pub fn new(up: bool, pt: f32) -> Long {
        Long { up, pt, done: 0, px: Vec::new(), first: 0, holes: Vec::new(), parts: Vec::new(), button: None, out: Vec::new(), old: None, last: None, aside: None, zone: (0.0, 0.0), part: 0, torn: false, covered: false }
    }

    /// Whether a screen there shows more of the page than the last one, or what is hidden on it. `part`: goes up by one where the joiner lost the way.
    pub fn wants(&self, off: f32, part: u32) -> bool {
        !self.torn && self.last.as_ref().is_none_or(|l| {
            // the check of a page's end goes back by more than a button is high
            let beside = !l.hidden.is_empty() && self.aside.is_none() && (40.0 * self.pt..160.0 * self.pt).contains(&(l.said - off));
            part != self.part || off - l.said >= 1.0 || beside
        })
    }

    /// The button is seen now, and it lay over the screens before this one, too.
    pub fn button(&mut self, r: Rect) {
        let Some(h) = self.last.as_ref().filter(|_| self.button.is_none()).map(|l| l.photo.h as f32) else { return };
        let r = if self.up { Rect::new(r.x, h - r.bottom(), r.w, r.h) } else { r };
        self.button = Some(r);
        let (a, b) = (r.x.max(0.0) as usize, (r.right().ceil().max(0.0) as usize).min(self.row() / 3));
        for &(from, to, at) in &self.parts {
            self.holes.extend((from.max(at + r.y as i64)..to.min(at + r.bottom().ceil() as i64)).filter(|_| a < b).map(|place| (place, a, b)));
        }
        let mut known = [self.old.take(), self.last.take(), self.aside.take()];
        for s in known.iter_mut().flatten() {
            s.hidden.push(r);
        }
        known.iter().flatten().for_each(|s| self.mend(s));
        [self.old, self.last, self.aside] = known;
    }

    /// `off` and `zone` as the joiner has them. `hidden` and `text` as they are on the screen.
    pub fn add(&mut self, mut photo: Photo, off: f32, part: u32, zone: (f32, f32), hidden: &[Rect], text: &[Rect]) {
        let h = photo.h as f32;
        let turn = |r: &Rect| if self.up { Rect::new(r.x, h - r.bottom(), r.w, r.h) } else { *r };
        if self.up {
            flip(&mut photo);
        }
        let luma = photo.px.chunks_exact(3).map(|p| ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u8).collect();
        let mut s = Screen { photo, luma, said: off, at: 0, hidden: hidden.iter().map(turn).collect(), text: text.iter().map(turn).map(|r| (r.y, r.bottom())).collect() };
        // the joiner learns the bars as the page moves
        let (near, far) = if self.up { (0.0, HEADING) } else { (HEADING, 0.0) };
        self.zone = (zone.0 + (SHINE + near) * self.pt, zone.1 - (SHINE + far) * self.pt);
        let Some(last) = self.last.take() else {
            (self.last, self.part) = (Some(s), part);
            return;
        };
        if part == self.part && off < last.said {
            if let Some(d) = self.shift(&s, &last) {
                s.at = last.at - d;
                self.mend(&s);
                self.aside = Some(s);
            }
            self.last = Some(last);
            return;
        }
        let joint = (part == self.part && (s.photo.w, s.photo.h) == (last.photo.w, last.photo.h)).then(|| self.shift(&last, &s)).flatten();
        let Some(d) = joint else {
            (self.last, self.torn) = (Some(last), true);
            return;
        };
        s.at = last.at + d;
        let to = self.joint(&s, d) + s.at;
        let old = self.old.take();
        self.fill(&last, &[Some(&s), old.as_ref()], to);
        self.mend(&s);
        (self.old, self.last, self.aside) = (Some(last), Some(s), None);
        if self.px.len() >= HIGH * self.row() {
            self.cut();
        }
    }

    fn row(&self) -> usize {
        self.last.as_ref().map_or(1, |l| l.photo.w * 3)
    }

    /// How many pixels the page moved from `a` to `b`. None: the pixels don't say what the joiner does.
    fn shift(&self, a: &Screen, b: &Screen) -> Option<i64> {
        let (w, pt) = (a.photo.w, self.pt);
        let said = (b.said - a.said).round() as i64;
        let around = (OFF * pt).ceil() as i64;
        let (from, to) = (self.zone.0.max(0.0) as i64, self.zone.1.min(a.photo.h as f32) as i64);
        // its scroll bar stands at the side
        let (left, right) = ((4.0 * pt) as usize, w - (12.0 * pt) as usize);
        // a button that isn't recognised yet stands still at a side while the page goes by
        let side = |x: usize| self.button.is_none() && ((x as f32) < SIDE * pt || x as f32 > w as f32 - SIDE * pt);
        let still = |x: usize, y: usize| a.luma[y * w + x].abs_diff(b.luma[y * w + x]) < 10;
        let mut best: Option<(u64, i64, u64, u64)> = None;
        for d in (said - around).max(1)..=said + around {
            if ((to - d - from) as f32) < BOTH * pt {
                break;
            }
            let (mut n, mut sum, mut bad) = (0u64, 0u64, 0u64);
            for y in (from as usize..(to - d) as usize).step_by(3) {
                let above = y + d as usize;
                for x in (left..right).step_by(5) {
                    if !a.hides(x, above) && !b.hides(x, y) {
                        let off = a.luma[above * w + x].abs_diff(b.luma[y * w + x]) as u64;
                        (n, sum, bad) = (n + 1, sum + off, bad + (off > 28 && !(side(x) && (still(x, above) || still(x, y)))) as u64);
                    }
                }
            }
            if n == 0 {
                continue;
            }
            let score = sum * 1000 / n;
            // a page without a mark on it fits everywhere: then as the joiner has it
            if best.is_none_or(|b| score < b.0 || score == b.0 && (d - said).abs() < (b.1 - said).abs()) {
                best = Some((score, d, bad, n));
            }
        }
        best.filter(|b| b.2 * 50 < b.3).map(|b| b.1)
    }

    /// The row of the new screen from which on it is taken: in both, between two lines of text, far from the bars.
    fn joint(&self, s: &Screen, d: i64) -> i64 {
        let (from, to) = (self.zone.0.max(0.0) as i64, self.zone.1.min(s.photo.h as f32) as i64 - d);
        let from = from.max(self.done - s.at).min(to);
        let mid = (from + to) / 2;
        let clear = |y: &i64| !s.text.iter().any(|t| *y as f32 > t.0 - 2.0 * self.pt && (*y as f32) < t.1 + 2.0 * self.pt);
        (from..=to).filter(clear).min_by_key(|y| (y - mid).abs()).unwrap_or(mid)
    }

    /// The page from where the picture ends to `to`, out of `s`. What something lies over there is taken from another screen.
    fn fill(&mut self, s: &Screen, others: &[Option<&Screen>], to: i64) {
        let w = s.photo.w;
        if to > self.done {
            self.parts.push((self.done, to, s.at));
        }
        for place in self.done..to {
            let y = (place - s.at) as usize;
            let start = self.px.len();
            self.px.extend_from_slice(s.row(y));
            for r in s.hidden.iter().filter(|r| (r.y..r.bottom()).contains(&(y as f32))) {
                let (a, b) = (r.x.max(0.0) as usize, (r.right().ceil().max(0.0) as usize).min(w));
                match others.iter().flatten().find(|o| self.shows(o, place, a, b)) {
                    Some(o) => self.px[start + a * 3..start + b * 3].copy_from_slice(&o.row((place - o.at) as usize)[a * 3..b * 3]),
                    None if a < b => self.holes.push((place, a, b)),
                    None => {}
                }
            }
        }
        self.done = self.done.max(to);
    }

    /// Whether this row of the page lies free on that screen, between the bars.
    fn shows(&self, o: &Screen, place: i64, a: usize, b: usize) -> bool {
        let y = place - o.at;
        y as f32 > self.zone.0 && (y as f32) < self.zone.1 && !(a..b).step_by(4).any(|x| o.hides(x, y as usize))
    }

    /// After a short step the button still hides a part of what it hid before.
    fn mend(&mut self, s: &Screen) {
        let n = s.photo.w * 3;
        for (place, a, b) in std::mem::take(&mut self.holes) {
            if self.shows(s, place, a, b) {
                let at = (place - self.first) as usize * n;
                self.px[at + a * 3..at + b * 3].copy_from_slice(&s.row((place - s.at) as usize)[a * 3..b * 3]);
            } else {
                self.holes.push((place, a, b));
            }
        }
    }

    /// What is ready becomes a picture of its own.
    fn cut(&mut self) {
        let n = self.row();
        self.covered |= !self.holes.is_empty();
        self.holes.clear();
        self.parts.clear();
        self.first = self.done;
        if !self.px.is_empty() {
            let mut p = Photo { w: n / 3, h: self.px.len() / n, px: std::mem::take(&mut self.px), facts: Vec::new() };
            if self.up {
                flip(&mut p);
            }
            self.out.push(p);
        }
    }

    /// The last screen down to its end, with the bar that is there.
    fn close(&mut self) {
        let Some(l) = self.last.take() else { return };
        let (old, aside) = (self.old.take(), self.aside.take());
        self.fill(&l, &[aside.as_ref(), old.as_ref()], l.at + l.photo.h as i64);
        self.last = Some(l);
        self.cut();
        (self.last, self.done, self.first) = (None, 0, 0);
    }

    /// From the top of the page down.
    pub fn finish(mut self) -> (Vec<Photo>, bool, bool) {
        self.close();
        if self.up {
            self.out.reverse();
        }
        (self.out, self.torn, self.covered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 390;
    const H: usize = 844;
    const TOP: usize = 90;
    const END: usize = 760;

    /// Rows of stripes that say which row it is, on paper, and noise as the video has it.
    fn page(n: usize) -> Vec<[u8; W]> {
        (0..n)
            .map(|y| {
                let mut r = [250u8; W];
                let (row, at) = (y / 44, y % 44);
                if (14..30).contains(&at) {
                    for (x, v) in r.iter_mut().enumerate().skip(16).take(220) {
                        let bit = (row * 2654435761 >> ((x - 16) / 14)) & 1;
                        *v = if bit == 1 && (x + at / 5) % 5 > 1 { 20 } else { 250 };
                    }
                }
                if at == 43 {
                    r[16..].fill(200);
                }
                r
            })
            .collect()
    }

    fn shot(page: &[[u8; W]], off: usize, button: Option<Rect>, noise: u8) -> (Photo, Vec<Rect>) {
        let mut px = Vec::with_capacity(W * H * 3);
        let mut seed = 1u32 + off as u32;
        for y in 0..H {
            for x in 0..W {
                let mut v = match y {
                    0..TOP => 60,
                    END.. => 90,
                    _ => page[off + y - TOP][x],
                };
                if button.is_some_and(|b| b.contains((x as f32, y as f32))) {
                    v = 128;
                }
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let e = if noise > 0 { (seed >> 24) as u8 % noise } else { 0 };
                px.extend([v.saturating_sub(e); 3]);
            }
        }
        let text = (0..page.len() / 44).map(|i| i * 44 + 14).filter(|y| *y >= off && y - off + 16 < END - TOP).map(|y| Rect::new(16.0, (y - off + TOP) as f32, 220.0, 16.0)).collect();
        (Photo { w: W, h: H, px, facts: Vec::new() }, text)
    }

    /// The offs as a page would have them; the joiner errs by up to 1.4 points.
    fn run(up: bool, offs: &[usize], button: Option<Rect>, noise: u8, lie: f32) -> (Vec<Photo>, bool, bool, Vec<[u8; W]>) {
        let p = page(3000);
        let mut l = Long::new(up, 1.0);
        for (i, &o) in offs.iter().enumerate() {
            let (s, t) = shot(&p, o, button, noise);
            let way = (o as f32 - offs[0] as f32).abs() + if i > 0 { [1.4, -1.2, 0.3][i % 3] + lie * (i == 2) as u8 as f32 } else { 0.0 };
            let zone = if up { ((H - END) as f32, (H - TOP) as f32) } else { (TOP as f32, END as f32) };
            if l.torn {
                assert!(!l.wants(way, 0));
                break;
            }
            assert!(l.wants(way, 0));
            l.add(s, way, 0, zone, button.as_slice(), &t);
        }
        let (v, torn, covered) = l.finish();
        (v, torn, covered, p)
    }

    fn rows_are(p: &Photo, page: &[[u8; W]], first: usize, noise: u8) {
        for y in TOP..p.h - (H - END) {
            for x in (0..W).step_by(3) {
                let (a, b) = (p.px[(y * W + x) * 3], page[first + y - TOP][x]);
                assert!(a.abs_diff(b) <= noise, "row {y}, {x}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_page_comes_out_whole_both_ways() {
        for noise in [0, 8] {
            let (v, torn, covered, p) = run(false, &[0, 301, 702, 1003, 1390], None, noise, 0.0);
            assert_eq!((v.len(), torn, covered, v[0].h), (1, false, false, H + 1390));
            rows_are(&v[0], &p, 0, noise);
            assert_eq!((v[0].px[0] > 45, v[0].px[(v[0].h * W - 1) * 3] > 80), (true, true));
            let (v, torn, _, p) = run(true, &[1390, 1003, 702, 301, 0], None, noise, 0.0);
            assert_eq!((v.len(), torn, v[0].h), (1, false, H + 1390));
            rows_are(&v[0], &p, 0, noise);
        }
    }

    #[test]
    fn a_button_over_the_page_is_not_in_the_picture() {
        let b = Rect::new(320.0, 400.0, 56.0, 56.0);
        let (v, torn, covered, p) = run(false, &[0, 120, 420, 700], Some(b), 0, 0.0);
        assert_eq!((v.len(), torn, covered), (1, false, false));
        rows_are(&v[0], &p, 0, 0);
        // steps shorter than the button is high
        for (up, offs) in [(false, [0, 45, 90, 390, 650]), (true, [700, 655, 610, 310, 110])] {
            let (v, torn, covered, p) = run(up, &offs, Some(b), 0, 0.0);
            assert_eq!((v.len(), torn, covered), (1, false, false), "{up}");
            rows_are(&v[0], &p, offs[0].min(offs[4]), 0);
        }
        // recognised only on the third screen
        for (up, offs) in [(false, [0, 90, 180, 400]), (true, [700, 610, 520, 300])] {
            let (p, mut l) = (page(3000), Long::new(up, 1.0));
            for (i, &o) in offs.iter().enumerate() {
                let (s, t) = shot(&p, o, Some(b), 0);
                let zone = if up { ((H - END) as f32, (H - TOP) as f32) } else { (TOP as f32, END as f32) };
                if i == 2 {
                    l.button(b);
                }
                l.add(s, (o as f32 - offs[0] as f32).abs(), 0, zone, if i < 2 { &[] } else { std::slice::from_ref(&b) }, &t);
            }
            let (v, torn, covered) = l.finish();
            assert_eq!((v.len(), torn, covered), (1, false, false), "{up}");
            rows_are(&v[0], &p, offs[0].min(offs[3]), 0);
        }
        // a page that doesn't move has only the one picture of what is there
        assert!(run(false, &[0], Some(b), 0, 0.0).2);
    }

    #[test]
    fn what_the_pixels_do_not_confirm_is_not_joined() {
        // the joiner is wrong by half a row
        let (v, torn, _, p) = run(false, &[0, 300, 600, 900], None, 0, 22.0);
        assert!(torn && v.len() == 1);
        assert_eq!(v[0].h, H + 300);
        rows_are(&v[0], &p, 0, 0);
        // nothing in both
        let (v, torn, ..) = run(false, &[0, 900], None, 0, 0.0);
        assert_eq!((v.len(), torn, v[0].h), (1, true, H));
        // another screen in the middle: nothing of it, nor of what comes after it
        let (p, other) = (page(3000), vec![[20u8; W]; 3000]);
        let mut l = Long::new(false, 1.0);
        for (i, (from, off)) in [(&p, 0), (&p, 300), (&other, 600), (&p, 600)].into_iter().enumerate() {
            let (s, t) = shot(from, off, None, 0);
            assert_eq!(l.wants(off as f32 + i as f32, 0), i < 3);
            if i < 3 {
                l.add(s, off as f32 + i as f32, 0, (TOP as f32, END as f32), &[], &t);
            }
        }
        let (v, torn, _) = l.finish();
        assert_eq!((v.len(), torn, v[0].h), (1, true, H + 300));
        rows_are(&v[0], &p, 0, 0);
    }

    #[test]
    fn a_step_back_adds_nothing() {
        let l = Long::new(false, 1.0);
        assert!(l.wants(0.0, 0));
        let p = page(3000);
        let mut l = l;
        let (s, t) = shot(&p, 0, None, 0);
        l.add(s, 0.0, 0, (TOP as f32, END as f32), &[], &t);
        assert!(!l.wants(0.4, 0) && !l.wants(-80.0, 0) && l.wants(2.0, 0) && l.wants(-80.0, 1));
    }

    #[test]
    fn at_the_end_a_step_back_shows_what_the_button_hides() {
        let (p, b, zone) = (page(3000), Rect::new(320.0, 400.0, 56.0, 56.0), (TOP as f32, END as f32));
        for back in [true, false] {
            let mut l = Long::new(false, 1.0);
            for off in [0, 120, 420].into_iter().chain(back.then_some(336)) {
                assert!(l.wants(off as f32, 0));
                let (s, t) = shot(&p, off, Some(b), 0);
                l.add(s, off as f32, 0, zone, &[b], &t);
            }
            let (v, torn, covered) = l.finish();
            assert_eq!((v.len(), torn, covered, v[0].h), (1, false, !back, H + 420));
            if back {
                rows_are(&v[0], &p, 0, 0);
            }
        }
    }
}
