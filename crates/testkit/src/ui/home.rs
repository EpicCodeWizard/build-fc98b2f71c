//! The Home Screen.

use super::*;

impl Ui {
    pub fn home(&mut self) {
        if self.dead_home {
            return;
        }
        self.black = false;
        (self.half_open, self.opens_at) = (false, None);
        if !self.locked() {
            if self.place == Place::Home {
                self.other(|l| l.home_on_home);
            }
            let back = std::mem::take(&mut self.from_spotlight) && self.home_to_spotlight && matches!(self.place, Place::App(_));
            self.place = if back { Place::Spotlight } else { Place::Home };
            self.over = (Place::Home, false);
            self.returned = back;
            self.page_two = false;
            self.assist = None;
            self.focused = false;
            self.begin(Move::Fade);
        }
    }

    /// Home by a swipe from the bottom edge: on the Home Screen everything moves, and nothing comes of it.
    pub fn swipe_home(&mut self) {
        self.swipes += 1;
        if self.swipe_astray {
            // as seen on a phone: every swipe led to another screen, and none to the Home Screen
            let next = if self.place == Place::Switcher { Place::ControlCenter } else { Place::Switcher };
            return self.go(next);
        }
        if self.place == Place::Home && !self.page_two {
            self.begin(Move::Lift);
        } else {
            self.home();
        }
    }

    pub(super) fn icon_rect(&self, i: usize) -> Rect {
        let (w, _) = self.size();
        Rect::new((0.155 + (i % 4) as f32 * 0.23) * w - 32.0, 70.0 + (i / 4) as f32 * 104.0, 64.0, 64.0)
    }

    pub(super) fn icon_at(&self, p: (f32, f32)) -> Option<usize> {
        (0..self.icons.len()).find(|&i| with_label(self.icon_rect(i)).has(p.0, p.1))
    }

    pub(super) fn draw_home(&self, s: &mut Scene, all: Rect) {
        s.fill(all, 0.0, Rgb(96, 140, 190));
        if self.wallpaper_moves {
            for i in 0..12 {
                let x = ((self.now as f32 * 260.0 + i as f32 * 90.0) % (all.w + 90.0)) - 90.0;
                s.fill(Rect::new(x, 0.0, 45.0, all.h), 0.0, Rgb(30, 60, 110));
            }
        }
        self.status_bar(s, WHITE);
        if self.page_two {
            for (i, t) in ["Compass", "Wallet", "Health", "Stocks", "Tips", "Books", "Home", "Maps"].iter().enumerate() {
                let r = self.icon_rect(i);
                s.fill(r, 14.0, BLUE);
                s.centred(r.centre().0, r.y + 82.0, 13.0, WHITE, false, t);
            }
            return;
        }
        if self.second_hand {
            let (c, k) = (self.icon_rect(6).centre(), (self.now * 6.0) as i32 % 8);
            s.fill(Rect::new(c.0 + k as f32 * 3.0 - 12.0, c.1 - 14.0, 3.0, 28.0), 0.0, WHITE);
        }
        let up = self.anim.filter(|a| a.1 == Move::Lift).map_or(0.0, |(t, _)| {
            // measured: it moves for 0.8 to 0.95 s, and in between stands still for up to 380 ms
            let t = self.now - t;
            60.0 * (t / 0.27).min((0.95 - t) / 0.3).clamp(0.0, 1.0) as f32
        });
        if self.home_searches {
            let r = Rect::new(all.w * 0.5 - 45.0, all.h - 130.0, 90.0, 30.0);
            s.fill(r, 15.0, Rgb(140, 170, 205));
            s.centred(r.centre().0, r.y + 21.0, 14.0, WHITE, false, "Search");
            s.hits.push((r, Act::Search));
        }
        for (i, &a) in self.icons.iter().enumerate().take(if self.widget { 4 } else { 99 }) {
            if self.badges && i % 3 == 0 {
                let r = self.icon_rect(i);
                s.fill(Rect::new(r.x + 50.0, r.y - 8.0, 22.0, 22.0), 11.0, Rgb(255, 59, 48));
                s.centred(r.x + 61.0, r.y + 8.0, 13.0, WHITE, false, "12");
            }
            let r = Rect { y: self.icon_rect(i).y - up, ..self.icon_rect(i) };
            let c = [Rgb(120, 120, 128), Rgb(250, 210, 80), Rgb(40, 130, 240), Rgb(240, 120, 90), Rgb(60, 160, 250), Rgb(90, 180, 230), Rgb(30, 30, 34), Rgb(20, 90, 60), Rgb(200, 90, 200), Rgb(250, 250, 250), Rgb(120, 60, 200)][a];
            s.fill(r, 14.0, c);
            if self.glints && (self.now * 8.0) as usize * 7 % 23 == i {
                s.fill(Rect::new(r.x + r.w - 2.0, r.y + 14.0, 2.0, 36.0), 0.0, WHITE);
            }
            // drawn, not text: a reader finds labels only
            let two: String = self.label(APPS[a].0).chars().take(2).collect();
            s.ops.push(Op::Text { x: r.x + 10.0, y: r.y + 45.0, size: 36.0, c: WHITE, bold: true, s: two });
            if !self.nameless {
                s.centred(r.centre().0, r.y + 82.0, 13.0, WHITE, false, self.label(APPS[a].0));
            }
            s.hits.push((with_label(r), Act::OpenApp(APPS[a].0.into())));
        }
        if self.half_open {
            // over the lower part, between the rows of apps and the bottom
            s.fill(Rect::new(0.0, all.h * 0.68, all.w, all.h * 0.3), 0.0, Rgb(20, 20, 24));
            for (i, t) in PRIVATE.iter().enumerate() {
                s.text(24.0, all.h * 0.74 + i as f32 * 40.0, 15.0, WHITE, false, t);
            }
        }
    }
}
