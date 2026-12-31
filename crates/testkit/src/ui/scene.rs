//! What one picture shows, and what lies over every screen: popups, the AssistiveTouch menu, the pointer.

use super::*;

/// What one picture shows.
#[derive(Default)]
pub struct Scene {
    pub ops: Vec<Op>,
    pub texts: Vec<(String, Rect)>,
    pub(super) hits: Vec<(Rect, Act)>,
    pub black: bool,
}

impl Scene {
    pub fn fill(&mut self, r: Rect, radius: f32, c: Rgb) {
        self.ops.push(Op::Fill { r, radius, c, a: 1.0 });
    }

    pub fn text(&mut self, x: f32, y: f32, size: f32, c: Rgb, bold: bool, s: &str) {
        if s.is_empty() {
            return;
        }
        self.texts.push((s.into(), Rect::new(x, y - size * 0.8, text_width(s, size, bold), size)));
        self.ops.push(Op::Text { x, y, size, c, bold, s: s.into() });
    }

    pub fn centred(&mut self, x: f32, y: f32, size: f32, c: Rgb, bold: bool, s: &str) {
        self.text(x - text_width(s, size, bold) / 2.0, y, size, c, bold, s);
    }

    /// Something opaque is about to be drawn over `r`.
    pub fn cover(&mut self, r: Rect) {
        self.texts.retain(|(_, t)| !t.meets(&r));
        self.hits.retain(|(h, _)| !h.within(&r));
    }

    /// Another scene, smaller, with its corner at that of `at`.
    pub(super) fn shrink(&mut self, own: Scene, at: Rect, k: f32) {
        let small = |r: Rect| Rect::new(at.x + r.x * k, at.y + r.y * k, r.w * k, r.h * k);
        // a page can be longer than the screen, and nothing of it shows outside its card
        let within = |r: Rect| {
            let (x, y) = (r.x.max(at.x), r.y.max(at.y));
            Rect::new(x, y, (r.x + r.w).min(at.x + at.w) - x, (r.y + r.h).min(at.y + at.h) - y)
        };
        let shows = |y: f32| (at.y..at.y + at.h).contains(&y);
        self.texts.extend(own.texts.into_iter().map(|(t, r)| (t, small(r))).filter(|(_, r)| shows(r.y + r.h)));
        self.ops.extend(own.ops.into_iter().filter_map(|op| match op {
            Op::Fill { r, radius, c, a } => Some(within(small(r))).filter(|r| r.w > 0.0 && r.h > 0.0).map(|r| Op::Fill { r, radius: radius * k, c, a }),
            Op::Text { x, y, size, c, bold, s } => shows(at.y + y * k).then(|| Op::Text { x: at.x + x * k, y: at.y + y * k, size: size * k, c, bold, s }),
            Op::Spinner { x, y, phase } => shows(at.y + y * k).then(|| Op::Spinner { x: at.x + x * k, y: at.y + y * k, phase }),
        }));
    }

    /// It has come so far, 0 to 1, over the screen from before. Words can be read once they are half there.
    fn come_through(&mut self, before: &Before, k: f32) {
        let ground = before.0.iter().find_map(|o| if let Op::Fill { c, .. } = o { Some(*c) } else { None }).unwrap_or(WHITE);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k) as u8;
        for op in &mut self.ops {
            match op {
                Op::Fill { a, .. } => *a *= k,
                Op::Text { c, .. } => *c = Rgb(mix(ground.0, c.0), mix(ground.1, c.1), mix(ground.2, c.2)),
                Op::Spinner { .. } => {}
            }
        }
        self.ops.splice(0..0, before.0.iter().cloned());
        if k < 0.5 {
            self.texts.clone_from(&before.1);
        }
    }

    pub(super) fn shift(&mut self, from: (usize, usize, usize), dx: f32) {
        for op in &mut self.ops[from.0..] {
            match op {
                Op::Fill { r, .. } => r.x += dx,
                Op::Text { x, .. } | Op::Spinner { x, .. } => *x += dx,
            }
        }
        self.texts[from.1..].iter_mut().for_each(|t| t.1.x += dx);
        self.hits[from.2..].iter_mut().for_each(|h| h.0.x += dx);
    }
}

/// An icon answers to its label too.
pub(super) fn with_label(r: Rect) -> Rect {
    Rect { h: r.h + 26.0, ..r }
}

pub(super) fn wrap(text: &str, size: f32, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text_width(&next, size, false) > width && !line.is_empty() {
                out.push(std::mem::replace(&mut line, word.into()));
            } else {
                line = next;
            }
        }
        out.push(line);
    }
    out
}

impl Ui {
    pub fn scene(&self) -> Scene {
        let mut s = self.light_scene();
        let own = self.page.as_ref().is_some_and(|p| p.own_colours()) && matches!(self.place, Place::App(_)) && self.stack.first() == Some(&"InputProbe");
        if self.dark && !s.black && !own {
            for op in &mut s.ops {
                if let Op::Fill { c, .. } | Op::Text { c, .. } = op {
                    *c = Rgb(255 - c.0, 255 - c.1, 255 - c.2);
                }
            }
        }
        if let Some((from, before)) = &self.fading {
            s.come_through(before, ((self.now - from) / self.fades.max(0.001)).clamp(0.0, 1.0) as f32);
        }
        s
    }

    pub(super) fn light_scene(&self) -> Scene {
        let mut s = Scene::default();
        let (w, h) = self.size();
        let all = Rect::new(0.0, 0.0, w, h);
        if !self.display_on || self.bank_hides && self.stack.last() == Some(&"Bank") && matches!(self.place, Place::App(_)) {
            s.fill(all, 0.0, INK);
            s.black = true;
            return s;
        }
        match &self.place {
            Place::Lock => {
                s.fill(all, 0.0, Rgb(38, 50, 92));
                s.centred(w / 2.0, 120.0, 18.0, WHITE, true, "Sunday, December 27");
                s.centred(w / 2.0, 210.0, 84.0, WHITE, true, "9:41");
                s.centred(w / 2.0, h - 30.0, 15.0, WHITE, false, "Swipe up to open");
                if let Some(n) = &self.lock_note {
                    s.centred(w / 2.0, 420.0, 17.0, WHITE, false, n);
                }
            }
            Place::Passcode => {
                s.fill(all, 0.0, Rgb(38, 50, 92));
                s.centred(w / 2.0, 180.0, 20.0, WHITE, false, "Enter Passcode");
                for i in 0..self.passcode.as_ref().map_or(6, |p| p.len()) {
                    let c = if i < self.typed_code.len() { WHITE } else { Rgb(90, 100, 140) };
                    s.fill(Rect::new(w / 2.0 - 75.0 + i as f32 * 26.0, 210.0, 13.0, 13.0), 6.5, c);
                }
                s.text(40.0, h - 40.0, 16.0, WHITE, false, "Emergency");
                s.text(w - 90.0, h - 40.0, 16.0, WHITE, false, "Cancel");
            }
            Place::Home => self.draw_home(&mut s, all),
            Place::Spotlight => self.draw_spotlight(&mut s, all),
            Place::Switcher => {
                s.fill(all, 0.0, Rgb(120, 128, 150));
                s.hits.push((all, Act::AssistItem("Home".into())));
                for (i, a) in self.recent.iter().enumerate().rev() {
                    let card = self.card(i);
                    if card.x > w || card.x + card.w < 0.0 {
                        continue;
                    }
                    // with its header, and over everything older
                    let whole = Rect::new(card.x, card.y - 42.0, card.w, card.h + 42.0);
                    s.cover(whole);
                    let mut own = Scene::default();
                    let front = self.stack.first() == Some(a);
                    self.draw_page(&mut own, if front { self.stack.last().copied().unwrap_or(a) } else { a }, if front { self.stack.len() } else { 1 });
                    s.fill(card, 24.0, WHITE);
                    s.shrink(own, card, 0.68);
                    s.fill(Rect::new(card.x + 4.0, card.y - 32.0, 26.0, 26.0), 7.0, BLUE);
                    s.text(card.x + 38.0, card.y - 14.0, 13.0, if self.faint { Rgb(130, 138, 160) } else { WHITE }, true, a);
                    if self.faint {
                        s.texts.pop();
                    }
                    s.hits.push((card, Act::OpenApp(a.to_string())));
                }
            }
            Place::MirrorList => {
                s.fill(all, 0.0, Rgb(60, 64, 78));
                s.centred(w / 2.0, 150.0, 20.0, WHITE, true, "Screen Mirroring");
                s.centred(w / 2.0, 260.0, 18.0, WHITE, false, &self.mirrors_to);
                s.hits.push((Rect::new(40.0, 236.0, w - 80.0, 40.0), Act::Mirror));
            }
            Place::ControlCenter | Place::NotificationCenter => {
                s.fill(all, 0.0, Rgb(70, 74, 88));
                let t = if self.place == Place::ControlCenter { "Screen Mirroring" } else { "No Older Notifications" };
                let up = if self.place == Place::NotificationCenter { self.notes_up } else { 0.0 };
                if up < 170.0 {
                    s.centred(w / 2.0, 200.0 - up, 20.0, WHITE, true, t);
                }
                if self.place == Place::NotificationCenter && up < 90.0 {
                    // it comes with the big clock of the lock screen
                    s.centred(w / 2.0, 150.0 - up, 64.0, WHITE, true, "9:41");
                }
                if let Some(n) = self.lock_note.as_ref().filter(|_| self.place == Place::NotificationCenter) {
                    s.centred(w / 2.0, 420.0 - up, 17.0, WHITE, false, n);
                }
                if self.place == Place::ControlCenter {
                    s.hits.push((Rect::new(60.0, 170.0, w - 120.0, 60.0), Act::MirrorList));
                }
            }
            Place::App(_) => self.draw_app(&mut s),
        }
        let mark = match &self.place {
            Place::Spotlight | Place::Switcher | Place::Lock | Place::NotificationCenter => Some(0.3),
            Place::App(a) if self.marked_app == Some(a.as_str()) => Some(0.3),
            Place::Home => Some(0.5),
            _ => None,
        };
        if let Some(y) = mark.filter(|_| self.marked) {
            s.fill(Rect::new(w - 40.0, h * y, 40.0, 40.0), 0.0, INK);
        }
        if self.pulled > 0.0 && matches!(self.place, Place::App(_)) {
            let r = Rect::new(0.0, 0.0, w, h * self.pulled);
            s.cover(r);
            s.fill(r, 0.0, Rgb(70, 74, 88));
            if self.marked {
                s.fill(Rect::new(w - 40.0, h * 0.15, 40.0, 40.0), 0.0, INK);
            }
        }
        if self.black && matches!(self.place, Place::App(_)) {
            s = Scene::default();
            s.fill(all, 0.0, INK);
            return s;
        }
        if let Some((r, ..)) = self.lit.as_ref().filter(|_| !self.no_light) {
            s.ops.push(Op::Fill { r: *r, radius: 8.0, c: Rgb(150, 150, 160), a: 0.4 });
        }
        if let Some((t, Move::Open)) = self.anim {
            let k = ((self.now - t) / Move::Open.secs()) as f32;
            let r = Rect::new(w * 0.5 * (1.0 - k), h * 0.5 * (1.0 - k), w * k, h * k);
            // until the end the window grows over the icons, without readable content
            s = Scene::default();
            self.draw_home(&mut s, all);
            s.cover(all);
            s.fill(r, 40.0 * (1.0 - k), WHITE);
            // An assumption, not measured on a phone: that of the Home Screen stays until the app's own is there
            self.status_bar(&mut s, if r.y > 20.0 { WHITE } else { INK });
        }
        if self.assistive && !self.locked() {
            let b = Rect::new(w - 62.0, self.assist_y.min(h - 60.0), 54.0, 54.0);
            s.cover(b);
            s.ops.push(Op::Fill { r: b, radius: 14.0, c: Rgb(60, 60, 66), a: 0.75 });
            s.fill(Rect::new(b.x + 14.0, b.y + 14.0, 26.0, 26.0), 13.0, Rgb(230, 230, 230));
            s.hits.push((b, Act::Assist));
        }
        if let Some(device) = self.assist {
            let r = Rect::new(40.0, h / 2.0 - 170.0, w - 80.0, 340.0);
            s.cover(r);
            s.fill(r, 30.0, Rgb(50, 50, 56));
            let items: &[&str] = if device {
                &["Lock Screen", "Rotate Screen", "Volume Up", "Volume Down", "Mute", "Shake", "Screenshot", "App Switcher"]
            } else {
                &["Notification Center", "Device", "Control Center", "Home"]
            };
            for (i, t) in items.iter().enumerate() {
                let c = Rect::new(r.x + (i % 2) as f32 * r.w / 2.0, r.y + 12.0 + (i / 2) as f32 * 80.0, r.w / 2.0, 76.0);
                s.centred(c.centre().0, c.y + 62.0, 14.0, WHITE, false, t);
                s.fill(Rect::new(c.centre().0 - 15.0, c.y + 12.0, 30.0, 30.0), 8.0, Rgb(200, 200, 205));
                s.hits.push((c, Act::AssistItem(t.to_string())));
            }
        }
        if let Some(p) = self.popup.as_ref().filter(|_| !self.locked()) {
            if self.marked {
                s.fill(Rect::new(w - 40.0, h * 0.7, 40.0, 40.0), 0.0, INK);
            }
            let hgt = 90.0 + p.buttons.len() as f32 * 46.0;
            let r = Rect::new((w - 280.0) / 2.0, (h - hgt) / 2.0, 280.0, hgt);
            s.ops.push(Op::Fill { r: all, radius: 0.0, c: INK, a: 0.3 });
            s.hits.clear();
            s.cover(r);
            s.fill(r, 16.0, WHITE);
            s.centred(w / 2.0, r.y + 32.0, 17.0, INK, true, &p.title);
            s.centred(w / 2.0, r.y + 58.0, 13.0, INK, false, &p.body);
            for (i, b) in p.buttons.iter().enumerate() {
                let c = Rect::new(r.x, r.y + 84.0 + i as f32 * 46.0, r.w, 46.0);
                s.fill(Rect::new(c.x, c.y, c.w, 1.0), 0.0, LINE);
                s.centred(w / 2.0, c.y + 30.0, 17.0, BLUE, false, b);
                s.hits.push((c, Act::Popup(i)));
            }
        }
        if !self.model.home_button {
            s.fill(Rect::new(w / 2.0 - 70.0, h - 13.0, 140.0, 5.0), 2.5, if self.locked() { WHITE } else { INK });
        }
        let over = self.pointer.filter(|_| self.hover && self.popup.is_some()).and_then(|p| s.hits.iter().find(|(r, _)| r.has(p.0, p.1)));
        if let Some((r, _)) = over {
            s.ops.push(Op::Fill { r: *r, radius: 10.0, c: Rgb(120, 120, 126), a: 0.5 });
        } else if let Some((x, y)) = self.pointer.filter(|_| self.assistive) {
            let seen = if self.pointer_fades > 0.0 { (1.0 - (self.now - self.pointed_at - self.pointer_fades) / 0.5).clamp(0.0, 1.0) } else { 1.0 };
            s.ops.push(Op::Fill { r: Rect::new(x - 9.5, y - 9.5, 19.0, 19.0), radius: 9.5, c: Rgb(110, 110, 114), a: 0.55 * seen as f32 });
        }
        s.texts.retain(|t| t.1.within(&all));
        s
    }

    pub(super) fn status_bar(&self, s: &mut Scene, c: Rgb) {
        s.text(44.0, 34.0, 16.0, c, true, &self.clock);
    }
}
