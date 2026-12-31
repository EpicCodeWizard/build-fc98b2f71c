//! Spotlight.

use super::*;

/// The on-screen keyboard: four rows of keys on a ground of their own.
pub fn keys(s: &mut Scene, all: Rect) {
    s.cover(Rect::new(0.0, all.h - 250.0, all.w, 250.0));
    s.fill(Rect::new(0.0, all.h - 250.0, all.w, 250.0), 0.0, Rgb(172, 177, 186));
    let one = (all.w - 6.0) / 10.0;
    for row in 0..4 {
        for i in 0..10 {
            s.fill(Rect::new(6.0 + i as f32 * one, all.h - 236.0 + row as f32 * 54.0, one - 6.0, 42.0), 5.0, WHITE);
        }
    }
}

impl Ui {
    /// By something other than its own function.
    pub(super) fn search_from_home(&mut self) {
        if self.place != Place::Home {
            self.spotlight();
        } else if self.opens_late > 0.0 {
            self.opens_at.get_or_insert(self.now + self.opens_late);
        } else {
            self.pull_open();
        }
    }

    pub(super) fn pull_open(&mut self) {
        if self.opens_half { self.half_open = true } else { self.spotlight() }
    }

    pub fn spotlight(&mut self) {
        if self.deaf > 0 {
            self.deaf -= 1;
        } else if self.place == Place::Spotlight {
            (self.place, self.focused) = self.over.clone();
            self.begin(Move::Fade);
        } else if !self.locked() {
            self.over = (self.place.clone(), self.focused);
            self.spotlight_full = self.now + self.spotlight_slow;
            self.returned = false;
            match self.place {
                Place::Home => self.other(|l| l.search_on_home),
                Place::App(_) => self.other(|l| l.search_over_app),
                _ => {}
            }
            self.place = Place::Spotlight;
            self.query = std::mem::take(&mut self.ahead);
            self.query_at = self.now;
            self.all_selected = false;
            self.spotlight_scroll = 0.0;
            self.begin(Move::Fade);
        }
    }

    /// The results move under the field, up to the last of them.
    pub(super) fn scroll_results(&mut self, down: f64) {
        if self.place == Place::Spotlight {
            self.spotlight_scroll = (self.spotlight_scroll + down).clamp(0.0, self.size().1 as f64 * 0.35);
        }
    }

    /// Spotlight's hits, best first.
    pub(super) fn found(&self) -> Vec<&'static str> {
        // as on a phone, "inputprobe" finds "Input Probe"
        let plain = |s: &str| s.to_lowercase().replace(' ', "");
        let q = plain(&self.query);
        let mut v: Vec<_> = APPS.iter().map(|a| a.0).filter(|a| !q.is_empty() && plain(self.label(a)).contains(&q)).collect();
        v.sort_by_key(|a| !plain(self.label(a)).starts_with(&q));
        v
    }

    pub(super) fn draw_spotlight(&self, s: &mut Scene, all: Rect) {
        if self.now < self.spotlight_full {
            // first only its field, over a Home Screen without its icons
            s.fill(all, 0.0, Rgb(96, 140, 190));
            s.fill(Rect::new(0.0, all.h * 0.8, all.w, all.h * 0.13), 0.0, Rgb(210, 214, 222));
            return;
        }
        s.fill(all, 0.0, Rgb(210, 214, 222));
        self.status_bar(s, INK);
        let high = self.keys_shown && self.comes.is_none();
        // of the field's lower edge
        let base = if high { all.h - 262.0 } else { all.h - 26.0 };
        if high {
            keys(s, all);
        }
        s.fill(Rect::new(16.0, base - 44.0, all.w - 32.0, 44.0), 12.0, WHITE);
        let tail: String = self.query.chars().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect();
        if tail.is_empty() {
            s.text(44.0, base - 16.0, 17.0, GREY, false, "Search");
        } else {
            if self.all_selected {
                s.fill(Rect::new(42.0, base - 34.0, text_width(&tail, 17.0, false) + 4.0, 24.0), 0.0, Rgb(170, 200, 250));
            }
            s.text(44.0, base - 16.0, 17.0, INK, false, &tail);
            if !self.caret_moved && !self.found().is_empty() {
                s.text(48.0 + text_width(&tail, 17.0, false), base - 16.0, 17.0, GREY, false, "- Open");
                s.texts.pop();
            }
        }
        if self.unfolded {
            s.fill(Rect::new(0.0, 260.0, all.w, all.h * 0.6), 0.0, Rgb(20, 20, 24));
        }
        let low = if all.w > all.h { 0.6 } else { 0.45 };
        if !self.caret_moved && !self.query.is_empty() {
            s.fill(Rect::new(24.0, all.h * low + 100.0, all.w - 48.0, all.h * 0.2), 12.0, WHITE);
        }
        for (i, t) in PRIVATE.iter().enumerate() {
            s.text(24.0, all.h * low + i as f32 * 40.0 - self.spotlight_scroll as f32, 15.0, INK, false, t);
        }
        if self.suggests && self.query.is_empty() {
            for (i, a) in APPS.iter().take(8).enumerate() {
                s.centred(all.w * (0.155 + 0.23 * (i % 4) as f32), 170.0 + (i / 4) as f32 * 96.0, 12.0, INK, false, self.label(a.0));
            }
        }
        if self.private_title && self.query.is_empty() {
            s.centred(all.w / 2.0, 90.0, 17.0, INK, true, PRIVATE[1]);
        }
        // hits follow the typing by a moment
        if self.comes.is_some() || self.query.is_empty() || self.now - self.query_at < 0.08 {
            return;
        }
        let found = self.found();
        if self.web_offer && found.len() == 1 && all.h > 800.0 && all.h > all.w {
            // the word at 287 points, where a phone had it
            let r = Rect::new(16.0, 258.0, all.w - 32.0, 44.0);
            s.fill(r, 10.0, WHITE);
            s.text(59.0, 293.0, 17.0, INK, false, self.label(found[0]));
            s.hits.push((r, Act::Web(self.query.clone())));
        }
        if found.is_empty() {
            s.text(24.0, 90.0, 15.0, GREY, false, "Search the Web");
        }
        let mut top = 64.0;
        if self.field_on_top {
            s.fill(Rect::new(16.0, top, all.w - 32.0, 44.0), 12.0, WHITE);
            s.text(44.0, top + 28.0, 17.0, INK, false, &tail);
            top += 60.0;
        }
        if let Some(o) = self.store_offer.filter(|o| self.query.eq_ignore_ascii_case(o)) {
            let r = Rect::new(16.0, top, all.w - 32.0, 66.0);
            s.fill(r, 14.0, WHITE);
            s.text(r.x + 70.0, r.y + 40.0, 18.0, INK, true, o);
            s.hits.push((r, Act::Web("the App Store".into())));
            top += 74.0;
        }
        if let Some(c) = self.contact {
            let r = Rect::new(16.0, top, all.w - 32.0, 66.0);
            s.fill(r, 14.0, WHITE);
            s.text(r.x + 70.0, r.y + 40.0, 18.0, INK, true, c);
            s.hits.push((r, Act::Call));
            top += 74.0;
        }
        if found.is_empty() && self.query.contains('.') {
            let r = Rect::new(16.0, top, all.w - 32.0, 66.0);
            let host = self.query.split("://").last().unwrap_or("").split('/').next().unwrap_or("").to_owned();
            s.fill(r, 14.0, WHITE);
            s.text(r.x + 70.0, r.y + 40.0, 18.0, INK, true, &host);
            s.hits.push((r, Act::Web(self.query.clone())));
            if self.links_twice {
                let r = Rect::new(16.0, top + 74.0, all.w - 32.0, 66.0);
                s.fill(r, 14.0, WHITE);
                s.text(r.x + 70.0, r.y + 40.0, 18.0, INK, false, &host);
                s.hits.push((r, Act::Web(self.query.clone())));
            }
            return;
        }
        if self.now - self.query_at < self.stale_results {
            for (i, t) in ["Earlier search", "Another one", "And a third"].iter().enumerate() {
                s.text(24.0, 80.0 + i as f32 * 26.0, 15.0, GREY, false, t);
            }
            top += 90.0;
        }
        for (i, a) in found.iter().enumerate() {
            let r = Rect::new(16.0, top + i as f32 * 74.0, all.w - 32.0, 66.0);
            s.fill(r, 14.0, WHITE);
            s.fill(Rect::new(r.x + 10.0, r.y + 10.0, 46.0, 46.0), 10.0, BLUE);
            s.text(r.x + 70.0, r.y + 40.0, 18.0, INK, i == 0, if self.odd_name { "Xq Zv" } else { self.label(a) });
            s.hits.push((r, Act::OpenApp(a.to_string())));
        }
    }
}
