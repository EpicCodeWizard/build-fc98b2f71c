//! What fingers, keys, wheel and pointer do.

use super::*;

impl Ui {
    pub fn point(&mut self, p: (f32, f32), secs: f64) {
        if self.assistive && self.display_on {
            let from = self.pointer.unwrap_or((self.size().0 / 2.0, self.size().1 / 2.0));
            self.pointed_at = self.now + secs;
            self.glide = Some((from, p, self.now, secs.max(0.001)));
        }
    }

    pub(super) fn field(&mut self) -> Option<&mut String> {
        match self.place {
            Place::Spotlight if self.returned && self.numb => None,
            Place::Spotlight => Some(&mut self.query),
            Place::App(_) if self.focused => Some(&mut self.note),
            _ => None,
        }
    }

    pub fn typed(&mut self, c: char) {
        self.caret_moved = false;
        self.spotlight_scroll = 0.0;
        if self.popup_at.as_ref().is_some_and(|p| self.note.chars().count() + 1 >= p.0) {
            self.popup = self.popup_at.take().map(|p| p.1);
        }
        if self.lost_keys > 0 {
            self.lost_keys -= 1;
            return;
        }
        let c = if self.no_shift { c.to_ascii_lowercase() } else { c };
        // somewhere else in the alphabet
        let c = if self.garbles && c.is_ascii_alphabetic() { (b'a' + (c.to_ascii_lowercase() as u8 - b'a' + 7) % 26) as char } else { c };
        if self.popup.is_some() {
            return;
        }
        if self.place == Place::Passcode {
            let Some(code) = self.passcode.clone() else { return };
            // 4 and 6 digits end by themselves, everything else with Return
            let digits = matches!(code.len(), 4 | 6) && code.bytes().all(|b| b.is_ascii_digit());
            if c != '\n' && (!digits || c.is_ascii_digit()) {
                self.typed_code.push(c);
            }
            if digits && self.typed_code.len() == code.len() || !digits && c == '\n' && !self.typed_code.is_empty() {
                self.code_tries += 1;
                if std::mem::take(&mut self.typed_code) == code {
                    self.unlock();
                }
            }
            return;
        }
        let now = self.now;
        if let Some(p) = self.own_page() {
            return p.typed(c, now);
        }
        self.on_home.2 += self.at_home() as u32;
        self.elsewhere.push(c);
        if self.home_searches && self.place == Place::Home {
            self.search_from_home();
        }
        let (all, now) = (std::mem::take(&mut self.all_selected), self.now);
        if let Some(f) = self.field() {
            if all {
                f.clear();
            }
            f.push(c);
            self.query_at = now;
        } else if self.place == Place::Home {
            self.ahead.push(c);
        }
    }

    pub fn key(&mut self, chord: &str) {
        self.chords.push(chord.into());
        let now = self.now;
        if self.own_page().is_some_and(|p| p.key(chord, now)) {
            return;
        }
        let probe = self.stack.first() == Some(&"InputProbe") && matches!(self.place, Place::App(_));
        self.black = probe && chord == "cmd+0";
        match chord {
            "cmd+l" if probe => {
                let mut l = Lab::list();
                l.key("cmd+l", now);
                self.show(l);
            }
            "return" | "enter" if self.place == Place::Spotlight && self.returned && self.numb => {}
            "return" | "enter" if self.place == Place::Spotlight && self.returns > 0 => self.returns -= 1,
            // the button that a question prefers, whatever it is
            "return" | "enter" | "cmd+return" | "cmd+enter" if self.popup.is_some() => {
                if let Some(p) = self.popup.take() {
                    self.answered.push(p.buttons.last().cloned().unwrap_or_default());
                }
            }
            "return" | "enter" if self.place == Place::Spotlight && self.contact.is_some() => self.called += 1,
            "return" | "enter" if self.place == Place::Spotlight => {
                if self.query.contains("://") {
                    self.url = Some(self.query.clone());
                    self.stack = vec!["Safari"];
                    self.open_app("Safari");
                } else if let Some(a) = self.found().first() {
                    self.open_app(a);
                }
            }
            "return" | "enter" if self.sends && self.focused => {
                let t = std::mem::take(&mut self.note);
                self.sent.push(t);
            }
            "return" | "enter" => self.typed('\n'),
            "esc" if self.place == Place::Spotlight => self.home(),
            "cmd+a" => {
                self.all_selected = self.field().is_some();
                self.caret_moved = true;
            }
            "cmd+space" if self.home_searches => self.search_from_home(),
            "cmd+h" if self.no_cmd_h => {}
            "cmd+h" if matches!(self.place, Place::Spotlight | Place::App(_)) => self.home(),
            "ctrl+h" if self.field().is_some() => self.key("backspace"),
            // only moves the caret
            "ctrl+a" => (self.all_selected, self.caret_moved) = (false, true),
            c if probe && c.strip_prefix("cmd+").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| (1..=TABS.len()).contains(&n)) => {
                self.act(Act::Tab(TABS[c[4..].parse::<usize>().unwrap_or(1) - 1]));
            }
            "cmd+r" if probe => {
                self.note.clear();
                self.stack.truncate(2);
            }
            "backspace" if self.lost_keys > 0 => self.lost_keys -= 1,
            "backspace" if self.place == Place::Passcode => drop(self.typed_code.pop()),
            "backspace" => {
                let all = std::mem::take(&mut self.all_selected);
                if let Some(f) = self.field() {
                    if all {
                        f.clear();
                    } else {
                        f.pop();
                    }
                }
            }
            _ => {}
        }
    }

    /// Sideways: only the strip moves, and only with the pointer over it.
    pub fn pan(&mut self, right: f64) {
        self.on_home.1 += self.at_home() as u32;
        let (at, now) = (self.pointer, self.now);
        if let (Some(at), Some(p)) = (at, self.own_page()) {
            return p.wheel(at, 0.0, right, now);
        }
        if self.wheel_searches && self.place == Place::Home {
            return self.search_from_home();
        }
        let over = self.pointer.is_some_and(|p| (LIST_TOP..LIST_TOP + STRIP).contains(&p.1));
        if matches!(self.stack.last(), Some(&"Carousel" | &"2Scr")) && matches!(self.place, Place::App(_)) && self.popup.is_none() && over {
            self.strip.1 += right * 7.0;
        }
    }

    pub fn wheel(&mut self, down: f64) {
        self.on_home.1 += self.at_home() as u32;
        let (at, now) = (self.pointer, self.now);
        if let (Some(at), Some(p)) = (at, self.own_page()) {
            return p.wheel(at, down, 0.0, now);
        }
        if self.wheel_searches && self.place == Place::Home {
            return self.search_from_home();
        }
        self.scroll_results(down);
        // over the title it does nothing while the list is at its top
        let on_title = self.offset() <= 0.0 && self.pointer.is_some_and(|p| p.1 < self.size().1 * 0.18);
        let mut down = down;
        if self.edge_swallows > 0.0 && matches!(self.place, Place::App(_)) {
            if down * self.edge_push.1 < 0.0 {
                if self.now - self.edge_push.0 < self.edge_swallows {
                    return;
                }
                if std::mem::take(&mut self.edge_shortens) {
                    // all the turns of one step
                    self.short_until = self.now + 0.6;
                }
                if self.now < self.short_until {
                    down *= 0.27;
                }
            }
            let (at, most) = (self.offset(), self.stack.last().map_or(0.0, |p| self.scroll_end(p)));
            if down < 0.0 && at <= 0.5 || down > 0.0 && at >= most - 0.5 {
                self.edge_push = (self.now, down);
            }
        }
        if let (Place::App(_), Some(p), None, false) = (&self.place, self.stack.last(), &self.popup, on_title) {
            // friction 7/s: this speed runs out after `down` points
            self.scroll.entry(p).or_default().1 += down * 7.0;
        }
    }

    fn at_home(&self) -> bool {
        matches!(self.place, Place::Home | Place::Spotlight)
    }

    pub fn down(&mut self, p: (f32, f32)) {
        self.touches += 1;
        self.on_home.0 += self.at_home() as u32;
        self.assist_held = self.assistive && !self.locked() && Rect::new(self.size().0 - 62.0, self.assist_y, 54.0, 54.0).has(p.0, p.1);
        if self.assist_held {
            return;
        }
        let icon = (self.place == Place::Home).then(|| self.icon_at(p)).flatten();
        if let Some(s) = self.stack.last().and_then(|p| self.scroll.get_mut(p)) {
            s.1 = 0.0;
        }
        self.drag = Some(Drag { from: p, last: p, at: self.now, began: self.now, speed: 0.0, moved: false, icon });
        let now = self.now;
        if let Some(own) = self.own_page() {
            own.down(p, now);
        }
    }

    pub fn drag_to(&mut self, p: (f32, f32)) {
        let now = self.now;
        if self.assist_held {
            self.assist_y = (p.1 - 27.0).clamp(40.0, self.size().1 - 60.0);
            return;
        }
        let Some(d) = &mut self.drag else { return };
        let dy = (p.1 - d.last.1) as f64;
        d.speed = -dy / (now - d.at).max(0.004);
        let away = (p.0 - d.from.0).hypot(p.1 - d.from.1);
        d.moved |= away > 8.0;
        self.furthest = self.furthest.max(away);
        let dx = (p.0 - d.last.0) as f64;
        let level = (p.0 - d.from.0).abs() > (p.1 - d.from.1).abs();
        (d.last, d.at) = (p, now);
        if let Some(own) = self.own_page() {
            return own.drag(p, now);
        }
        self.scroll_results(-dy);
        if self.place == Place::Switcher && level {
            let most = (self.recent.len().saturating_sub(1) as f32 * self.size().0 * CARDS) as f64;
            let next = self.fan + dx;
            self.fan = if (0.0..=most).contains(&next) { next } else { self.fan + dx * 0.3 };
        }
        if let (Place::App(_), Some(p), true) = (&self.place, self.stack.last().copied(), self.drag_scrolls) {
            let most = self.scroll_end(p);
            let s = self.scroll.entry(p).or_default();
            // past the end the content follows at half the pace
            let next = s.0 - dy;
            s.0 = if (0.0..=most).contains(&next) { next } else { s.0 - dy * 0.5 };
            self.bar = 1.4;
        }
    }

    pub fn up(&mut self) {
        if std::mem::take(&mut self.assist_held) {
            return;
        }
        let Some(d) = self.drag.take() else { return };
        let now = self.now;
        if (d.moved || now - d.began > 0.5)
            && let Some(own) = self.own_page()
        {
            return own.up(d.last, now);
        }
        if !d.moved {
            if self.now - d.began > 0.5 {
                self.hold(d.from);
            } else {
                self.tap(d.from);
            }
            return;
        }
        let (dx, w) = (d.last.0 - d.from.0, self.size().0);
        if matches!(self.place, Place::App(_)) && dx.abs() > (d.last.1 - d.from.1).abs() && dx.abs() > 60.0 && d.from.0 > 12.0 {
            let row = self.row();
            let at = self.scene().hits.iter().find(|(r, _)| r.has(d.from.0, d.from.1) && r.w > w - 40.0 && (r.h - row).abs() < 1.0).map(|h| h.0);
            // as measured: at 0.2 of the width from the side it is done, at 0.25 the row only stays open
            let end = if dx < 0.0 { d.last.0 } else { w - d.last.0 } / w;
            if let Some(r) = at {
                if self.bare_rows {
                    return self.tap(d.from);
                }
                *(if end < 0.225 { &mut self.row_actions } else { &mut self.rows_opened }) += 1;
                self.open_row = Some(r);
            }
        }
        match self.place {
            Place::Lock if d.from.1 - d.last.1 > 150.0 => {
                if self.passcode.is_none() {
                    return self.unlock();
                }
                self.place = Place::Passcode;
                self.begin(Move::Fade);
            }
            Place::Home if self.home_searches && d.last.1 - d.from.1 > 60.0 => self.search_from_home(),
            Place::Home => {
                if let (Some(a), Some(b)) = (d.icon.filter(|_| d.at - d.began > 0.4), self.icon_at(d.last)) {
                    let i = self.icons.remove(a);
                    self.icons.insert(b, i);
                }
            }
            Place::Switcher => {
                let most = |n: usize, w: f32| (n.saturating_sub(1) as f32 * w * CARDS) as f64;
                self.fan = self.fan.clamp(0.0, most(self.recent.len(), self.size().0));
                let up = d.from.1 - d.last.1;
                // a slow one, or a finger that rests before it lifts, lets the card spring back
                let thrown = up > 100.0 && up > (d.last.0 - d.from.0).abs() && self.now - d.at < 0.05 && d.speed > 600.0 && !self.sticky;
                if let Some(i) = (0..self.recent.len()).find(|&i| self.card(i).has(d.from.0, d.from.1)).filter(|_| thrown) {
                    let app = self.recent.remove(i);
                    self.closed.push(app);
                    if self.stack.first() == Some(&app) {
                        self.stack = vec!["Settings"];
                    }
                    self.fan = self.fan.min(most(self.recent.len(), self.size().0));
                    if self.recent.is_empty() {
                        self.place = Place::Home;
                    }
                    self.begin(Move::Fade);
                }
            }
            Place::App(_) if self.now - d.at < 0.05 && self.drag_scrolls => {
                if let Some(s) = self.stack.last().and_then(|p| self.scroll.get_mut(p)) {
                    s.1 = d.speed.clamp(-4000.0, 4000.0);
                }
            }
            _ => {}
        }
    }

    pub(super) fn hold(&mut self, p: (f32, f32)) {
        if self.icon_at(p).is_some() && self.place == Place::Home {
            self.popup = Some(Popup::new("Icon options", "", &["Edit Home Screen", "Remove App"]));
        }
    }

    pub fn tap(&mut self, p: (f32, f32)) {
        self.touches += 1;
        self.on_home.0 += self.at_home() as u32;
        self.landed.push(p);
        if std::mem::take(&mut self.black) {
            return;
        }
        if let Some(p) = self.popup_by_tap.take() {
            self.popup = Some(p);
            return;
        }
        // the first tap elsewhere only closes it
        if let Some(r) = self.open_row.take() {
            self.row_actions += (r.has(p.0, p.1) && p.0 > r.x + r.w - 80.0) as u32;
            return;
        }
        let hit = self.scene().hits.into_iter().rev().find(|(r, _)| r.has(p.0, p.1));
        let now = self.now;
        if matches!(hit, None | Some((_, Act::Page(_))))
            && let Some(own) = self.own_page()
        {
            let id = if let Some((_, Act::Page(i))) = hit { Some(i) } else { None };
            return own.tap(id, p, now);
        }
        match hit {
            Some((r, a @ (Act::Push(_) | Act::Back))) if self.pause > 0.0 => self.lit = Some((r, a, self.now + self.pause)),
            Some((_, a)) => self.act(a),
            None => self.act(Act::Nothing),
        }
    }

    /// The middle of the row that opens this page, if it shows.
    pub fn place_of(&self, page: &str) -> Option<(f32, f32)> {
        self.scene().hits.iter().find(|(_, a)| matches!(a, Act::Push(p) if *p == page)).map(|(r, _)| r.centre())
    }

    pub(super) fn act(&mut self, act: Act) {
        match act {
            Act::OpenApp(a) if self.place == Place::Spotlight && self.rows_go > 0.0 => {
                if !self.words_stay {
                    self.query.clear();
                }
                self.query_at = self.now;
                self.comes = Some((self.now + self.rows_go, a));
            }
            Act::OpenApp(a) if self.place == Place::Spotlight && self.starts_slow > 0.0 => {
                self.place = Place::Home;
                self.begin(Move::Fade);
                self.starts = Some((self.now + self.starts_slow, a));
            }
            Act::OpenApp(a) => self.open_app(&a),
            Act::Push(page) => {
                if page == "Software Update" {
                    self.loading_until = self.now + self.checks_for;
                }
                self.scroll.insert(page, (0.0, 0.0));
                self.stack.push(page);
                self.begin(Move::Push);
            }
            Act::Back if self.stack.len() < 2 => {}
            Act::Back => {
                self.stack.pop();
                self.focused = false;
                self.begin(Move::Push);
            }
            Act::Tab(t) => {
                self.stack.truncate(1);
                self.stack.push(t);
                self.focused = t == "4Txt";
            }
            Act::Toggle(l) if l == "AssistiveTouch" => self.assistive = !self.assistive,
            Act::Toggle(l) => {
                if !self.on.remove(&l) {
                    self.on.insert(l);
                }
            }
            Act::Count(l) => *self.counts.entry(l).or_default() += 1,
            Act::Focus => self.focused = true,
            Act::Popup(i) => {
                if let Some(d) = self.popup.take() {
                    self.answered.push(d.buttons[i].clone());
                }
            }
            Act::Search => self.search_from_home(),
            Act::Assist => self.assist = Some(false),
            Act::AssistItem(i) => self.assist_item(&i),
            Act::Web(_) if self.links_slow => self.links_tapped += 1,
            Act::Web(a) => {
                self.url = Some(a);
                self.stack = vec!["Safari"];
                self.open_app("Safari");
            }
            Act::Call => self.called += 1,
            Act::MirrorList => self.go(Place::MirrorList),
            Act::Mirror => self.mirrored += 1,
            Act::Nothing | Act::Page(_) => self.assist = None,
        }
    }

    /// AssistiveTouch's menu is open.
    pub fn assist_open(&self) -> bool {
        self.assist.is_some()
    }

    pub fn assist_close(&mut self) {
        self.assist = None;
    }

    pub(super) fn assist_item(&mut self, item: &str) {
        self.assist = None;
        match item {
            "Device" => self.assist = Some(true),
            "Home" => self.home(),
            "App Switcher" => self.switcher(),
            "Lock Screen" => self.lock(),
            "Control Center" => self.go(Place::ControlCenter),
            "Notification Center" => self.go(Place::NotificationCenter),
            other => self.system.push(other.into()),
        }
    }
}
