//! The Home Screen: the way there, and the proof that it is one.

use super::*;

/// So long after a swipe from the bottom edge began, icons that rose with it have fallen back. Measured: 1.35 and 1.48 s.
pub(super) const FINGER_HOME: Duration = Duration::from_millis(2000);

/// Where two pictures differ, for the debug numbers: parts of the height from and to, and the share of the area.
pub(super) fn shape(a: &Frame, b: &Frame) -> [f32; 3] {
    let h = size_of(b).1 as f32;
    let v = vision::changed_boxes(Thumb::of(&**a), Thumb::of(&**b));
    let all = v.iter().fold(Rect::default(), |p, q| p.union(q));
    [all.y / h, all.bottom() / h, v.iter().map(Rect::area).sum::<f32>() / (h * size_of(b).0 as f32)]
}

/// `b` is the same page of apps as `a`: names stand in nearly all the same places, and most of them are the same ones. The
/// reader slips more often than one expects: on a phone 3 of 16 names came out differently a second later.
pub(crate) fn same_grid(a: &[(String, Rect)], b: &[(String, Rect)]) -> bool {
    let place = |r: &Rect| b.iter().find(|(_, q)| q.iou(r) > 0.5);
    let places = a.iter().filter(|(_, r)| place(r).is_some()).count();
    let names = a.iter().filter(|(n, r)| place(r).is_some_and(|(m, _)| m == n || vision::similarity(m, n) > 0.75)).count();
    // another page of the Home Screen has the same places, but shares only the names in the dock
    !a.is_empty() && places * 5 >= a.len() * 4 && names * 5 >= a.len() * 3
}

/// See `app_grid`. `w` and `h` are the size of the picture.
pub(crate) fn grid_of(lines: &[TextLine], (w, h): (f32, f32)) -> Vec<(String, Rect)> {
    // the columns of one phone (14 Plus); a guess for others, with room for them
    // digits in such rows are a calculator
    let all: Vec<(String, Rect)> = lines.iter().filter(|l| l.text.chars().filter(|c| c.is_alphabetic()).count() >= 2 && l.bounds.w < w * 0.3).map(|l| (l.text.clone(), l.bounds)).collect();
    let column = |r: &Rect| (0..4).find(|c| (r.center().0 / w - (0.155 + 0.23 * *c as f32)).abs() < 0.06);
    let row = |r: &Rect| {
        let mut v: Vec<i32> = all.iter().filter(|(_, q)| (q.center().1 - r.center().1).abs() < r.h * 0.6).filter_map(|(_, q)| column(q)).collect();
        v.sort();
        v.dedup();
        v.len()
    };
    // Nine segments of an app stand in these columns too, with others between them. Beside three icons of the Home Screen there is
    // no room for a widget, and so for no words between them; one more is forgiven to the reader. And the names of a tab bar stand lower than those of any icon: the dock has none
    let between = |r: &Rect| all.iter().filter(|(_, q)| (q.center().1 - r.center().1).abs() < r.h * 0.6 && column(q).is_none()).count();
    let bar = |r: &Rect| h > w && r.center().1 > h * 0.92;
    let grid: Vec<_> = all.iter().filter(|(_, r)| column(r).is_some() && row(r) >= 3 && between(r) < 2 && !bar(r)).cloned().collect();
    // a page can be mostly widgets, with one row of apps left
    if grid.len() >= 4 { grid } else { Vec::new() }
}

/// Squares of the small picture, 8 of its pixels wide. Each of those is 8 of the screen's.
const CELL: usize = 8;
/// A square with less contrast than this is plain, and looks like any other plain one.
const PLAIN: f32 = 6.0;
/// So many squares with something on them make a picture that can be told from others.
const TELLING: usize = 16;

/// How a Home Screen looks that shows no names: with large icons, or a first page of widgets. In memory only.
///
/// Compared square by square, those with something on them, and each by its pattern alone: badges, a clock and a widget may
/// change, and the wallpaper may be darker. In Spotlight and an open folder the icons are gone or blurred.
#[derive(Clone)]
pub struct HomeLook {
    px: Vec<u8>,
    size: (usize, usize),
}

impl HomeLook {
    fn of(t: Thumb) -> Option<HomeLook> {
        let l = HomeLook { px: t.px.get(..t.width * t.height)?.to_vec(), size: (t.width, t.height) };
        let full = l.cells().filter(|&at| spread(&l.square(at, &l.px)).1 >= PLAIN).count();
        (full >= TELLING).then_some(l)
    }

    fn cells(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let (w, h) = (self.size.0 / CELL, self.size.1 / CELL);
        // not the status bar: it is the same over many screens, and its clock runs
        (h / 16 + 1..h).flat_map(move |y| (0..w).map(move |x| (x * CELL, y * CELL)))
    }

    fn square(&self, (x, y): (usize, usize), px: &[u8]) -> [f32; CELL * CELL] {
        std::array::from_fn(|i| px[(y + i / CELL) * self.size.0 + x + i % CELL] as f32)
    }

    /// The part of the squares that show the same thing in `t`, 0 to 1.
    fn same(&self, t: Thumb) -> f32 {
        if (t.width, t.height) != self.size || t.px.len() < self.px.len() {
            return 0.0;
        }
        let (mut all, mut same) = (0, 0);
        for at in self.cells() {
            let (a, b) = (self.square(at, &self.px), self.square(at, t.px));
            let ((ma, sa), (mb, sb)) = (spread(&a), spread(&b));
            // what has come new counts as well: another page over an empty place
            if sa < PLAIN && sb < PLAIN {
                continue;
            }
            all += 1;
            let r = a.iter().zip(&b).map(|(p, q)| (p - ma) * (q - mb)).sum::<f32>() / (a.len() as f32 * sa.max(0.1) * sb.max(0.1));
            same += (r >= 0.7) as usize;
        }
        same as f32 / all.max(1) as f32
    }

    pub(crate) fn is(&self, t: Thumb) -> bool {
        self.same(t) >= 0.6
    }
}

/// Mean and standard deviation.
fn spread(v: &[f32]) -> (f32, f32) {
    let m = v.iter().sum::<f32>() / v.len() as f32;
    (m, (v.iter().map(|p| (p - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt())
}

impl Exec<'_> {
    /// The Home Screen, or what may be one while none is known.
    pub(super) fn looks_home(&mut self) -> Result<bool> {
        if lock(&self.u.home).is_some() || lock(&self.u.home_look).is_some() {
            return self.is_home();
        }
        match self.now() {
            Err(e) if e.code == Code::ProtectedScreen => Ok(false),
            r => {
                let f = r?;
                Ok(!self.app_grid(&f)?.is_empty())
            }
        }
    }

    /// The Home Screen is proven to show: whatever covers it without an input of ours was opened by the user.
    fn home_is_ours(&self) {
        if let Some(f) = &self.last {
            self.u.byhand.accept(f, true);
        }
    }

    /// After a finger that led to a screen nobody knows: the usual key once, and no more fingers.
    pub(super) fn last_home(&mut self) -> Result<bool> {
        self.hunches.retain(|h| h.0 != "home");
        self.drop_way("home");
        self.input(true, |h| h.home())?;
        let end = Instant::now() + self.pace.system;
        loop {
            self.settle_for(self.pace.launch)?;
            if self.looks_home()? && self.nothing_private() {
                self.home_is_ours();
                return Ok(true);
            }
            if Instant::now() >= end {
                break;
            }
            self.pump(Duration::from_millis(50))?;
        }
        self.lost = true;
        Err(Error::new(Code::TargetNotFound, "No key and no swipe led to a Home Screen that can be recognised. What shows now is not known, so nothing more was sent"))
    }

    /// Labels that stand in rows of four, as under the icons of the Home Screen, in any language. Spotlight's
    /// suggestions can look like that too, so this alone proves nothing.
    pub(super) fn app_grid(&mut self, f: &Frame) -> Result<Vec<(String, Rect)>> {
        let (w, h) = size_of(f);
        Ok(grid_of(&self.all_lines(f)?, (w as f32, h as f32)))
    }

    /// The Home Screen, as it was when the Home key led there.
    pub(super) fn is_home(&mut self) -> Result<bool> {
        let (home, look) = (lock(&self.u.home).clone().filter(|h| !h.is_empty()), lock(&self.u.home_look).clone());
        if home.is_none() && look.is_none() {
            return Ok(false);
        }
        let f = match self.now() {
            Err(e) if e.code == Code::ProtectedScreen => return Ok(false),
            r => r?,
        };
        if let Some(l) = look {
            let same = l.same(Thumb::of(&*f));
            debug::note("home_look", json!({ "same": same }));
            return Ok(l.is(Thumb::of(&*f)));
        }
        let home = home.unwrap_or_default();
        let now = self.app_grid(&f)?;
        let there = same_grid(&home, &now);
        if there {
            let same = home.iter().filter(|(n, r)| now.iter().any(|(m, q)| m == n && q.iou(r) > 0.5)).count();
            debug::note("is_home", json!({ "known": home.len(), "read": now.len(), "letter_by_letter": same }));
        }
        Ok(there)
    }

    /// Presses Home until it looks as it did before, or the key changes nothing any more: in an app and in Spotlight it
    /// does, but a press can get lost. "Nothing" goes by the names of the apps and their places, as a wallpaper or a widget
    /// may never stand still. A grid of apps that the key led to, and then left as it was, is remembered as the Home Screen.
    /// Says whether anything changed. Whoever has to be sure asks `is_home` after this.
    pub(super) fn go_home(&mut self) -> Result<bool> {
        let (mut any, mut same, mut led) = (false, 0, false);
        let mut last: Vec<(String, Rect)> = Vec::new();
        let marked = self.u.spotlight.load(Relaxed);
        // until it is known what shows, it may be Spotlight with somebody's searches
        self.u.private.store(true, Relaxed);
        for _ in 0..6 {
            let changed = self.system_key("home", |h| h.home())?;
            any |= changed;
            self.settle_for(self.pace.launch)?;
            // first, as the name of an app can stand on its page where Spotlight had it
            if self.is_home()? {
                return self.arrived(any);
            }
            if self.spotlight_is_back()? {
                (same, led) = (0, false);
                last.clear();
                continue;
            }
            let grid = match self.now() {
                Err(e) if e.code == Code::ProtectedScreen => Vec::new(),
                r => {
                    let f = r?;
                    self.app_grid(&f)?
                }
            };
            if changed && grid.is_empty() && self.hands.way("home") == phone::Way::Gesture {
                return self.last_home();
            }
            if !changed || same_grid(&last, &grid) {
                // nothing worked before, and now every way was tried
                same += if changed || lock(&self.u.proven).contains("home") { 1 } else { 2 };
                if same >= 2 || led && !grid.is_empty() {
                    if !grid.is_empty() && led {
                        *lock(&self.u.home) = Some(grid);
                        *lock(&self.u.home_look) = None;
                        return self.arrived(any);
                    }
                    // no Spotlight over what may be the user's: closed again, it would leave a screen that nobody knows
                    if grid.is_empty() && !self.u.byhand.leaves() && !std::mem::replace(&mut self.looked, true) {
                        match self.prove_look()? {
                            Some(true) => return self.arrived(any),
                            Some(false) => {}
                            None => {
                                // still private: nothing of it is shown
                                self.lost = true;
                                return Err(Error::new(Code::TargetNotFound, "Home does nothing, and Spotlight may still be open. Nothing more was sent"));
                            }
                        }
                        // that may have ended anywhere
                        (same, led) = (0, false);
                        last.clear();
                        continue;
                    }
                    if led {
                        // a press led away from where it was, and another one changed nothing: that is no app switcher
                        self.u.switcher.store(false, SeqCst);
                    }
                    if marked && !led && !matches!(self.whether_it_opened(), Ok((_, Part::All))) {
                        // Home led nowhere, so Spotlight still shows as far as anybody knows
                        self.lost = true;
                        return Ok(any);
                    }
                    if self.nothing_private() {
                        self.home_is_ours();
                    } else {
                        self.lost = true;
                    }
                    return Ok(any);
                }
            } else {
                (same, led) = (0, true);
            }
            last = grid;
            debug::note("home", json!({ "changed": changed, "same": same, "labels": last.len() }));
        }
        self.lost = true;
        Err(Error::new(Code::TargetNotFound, "Home was pressed 6 times, and the screen went on changing without showing the Home Screen. Somebody may be using the phone"))
    }

    /// No names to go by, and Home changes nothing any more. It is the Home Screen if Spotlight's key leads away from this
    /// picture and Home back to it: from an app Home would lead elsewhere, and Spotlight closes by its key. None: Home did not
    /// lead out of Spotlight.
    fn prove_look(&mut self) -> Result<Option<bool>> {
        let f = match self.now() {
            Err(e) if e.code == Code::ProtectedScreen => return Ok(Some(false)),
            r => r?,
        };
        // keys on a lock screen count as tries of the passcode
        let locked = match self.u.says_locked(Duration::from_millis(1500)) {
            Some(l) => l,
            None => is_locked(&self.all_lines(&f)?.clone(), &f),
        };
        let Some(look) = HomeLook::of(Thumb::of(&*f)).filter(|_| !locked) else { return Ok(Some(false)) };
        self.u.private.store(true, Relaxed);
        if !self.spotlight_key()? {
            return Ok(Some(false));
        }
        self.settle_for(self.pace.launch)?;
        let shows = |x: &mut Self| match x.now() {
            Err(e) if e.code == Code::ProtectedScreen => Ok(false),
            r => r.map(|f| look.is(Thumb::of(&*f))),
        };
        // it can come up in parts
        let left = !shows(self)?;
        let mut out = false;
        for _ in 0..3 {
            if !self.system_key("home", |h| h.home())? {
                break;
            }
            out = true;
            self.settle_for(self.pace.launch)?;
            if shows(self)? {
                if left {
                    *lock(&self.u.home) = None;
                    *lock(&self.u.home_look) = Some(look);
                }
                return Ok(Some(left));
            }
        }
        Ok(out.then_some(false))
    }

    pub(super) fn home(&mut self) -> Result<()> {
        let r = self.home_as_ever();
        let there = self.last.clone().filter(|_| r.is_ok() && !self.unsure_home);
        // what was left may have been the user's
        if self.u.byhand.went_out(there.as_ref()) && r.is_ok() { Err(crate::byhand::in_use()) } else { r }
    }

    fn home_as_ever(&mut self) -> Result<()> {
        self.home_proven = false;
        let changed = self.go_home()?;
        if !self.home_proven && !self.is_home()? {
            // Spotlight could not be opened from it, or it has too little on it to be known again
            self.unsure_home = true;
            self.notes.push(format!("{UNSURE_HOME}: neither the names of its apps nor its look prove it. Check the image"));
        } else if !changed {
            self.notes.push("Nothing changed: the phone was on its Home Screen already".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names in the columns of the Home Screen that are none of its icons.
    #[test]
    fn segments_and_tab_bars_are_no_apps() {
        let size = (1284.0, 2778.0);
        let row = |names: &[&str], xs: &[f32], y: f32| -> Vec<TextLine> {
            names.iter().zip(xs).map(|(t, x)| TextLine { text: t.to_string(), bounds: Rect::new(x * size.0 - 50.0, y * size.1, 100.0, 36.0), confidence: 0.9, words: Vec::new() }).collect()
        };
        let columns = [0.155, 0.385, 0.615, 0.845];
        let nine: Vec<f32> = (0..9).map(|i| (i as f32 + 0.5) / 9.0).collect();
        assert!(grid_of(&row(&["Tap", "Scr", "Key", "Txt", "Pag", "Drg", "Btn", "Nav", "Reel"], &nine, 0.13), size).is_empty());
        // and with some of them not read
        assert!(grid_of(&row(&["Scr", "Txt", "Pag", "Drg", "Nav", "Reel"], &[nine[1], nine[3], nine[4], nine[5], nine[7], nine[8]], 0.13), size).is_empty());
        assert!(grid_of(&row(&["Library", "For You", "Albums", "Search"], &[0.125, 0.375, 0.625, 0.875], 0.955), size).is_empty());
        // one row of apps is enough, wherever icons can be, and a word that was read wrongly doesn't matter
        for y in [0.15, 0.5, 0.82] {
            let mut v = row(&["Mail", "Notes", "Clock", "Maps"], &columns, y);
            assert_eq!(grid_of(&v, size).len(), 4, "{y}");
            v.extend(row(&["xq"], &[0.27], y));
            assert_eq!(grid_of(&v, size).len(), 4, "{y}");
        }
    }

    /// As a phone read its Home Screen twice, a second apart: all 16 places, 13 of the names.
    #[test]
    fn a_page_of_apps_is_known_by_places_and_most_names() {
        let page = |name: fn(usize) -> String| (0..16).map(|i| (name(i), Rect::new((i % 4) as f32 * 300.0, (i / 4) as f32 * 300.0, 120.0, 30.0))).collect::<Vec<_>>();
        let home = page(|i| format!("Program {i}"));
        assert!(same_grid(&home, &page(|i| if i < 13 { format!("Program {i}") } else { "xq".into() })));
        // the next page: only the dock is the same
        assert!(!same_grid(&home, &page(|i| if i >= 12 { format!("Program {i}") } else { format!("Other thing {i}") })));
        // the same names somewhere else, as in Spotlight
        assert!(!same_grid(&home, &home.iter().map(|(n, r)| (n.clone(), Rect::new(r.x, r.y + 90.0, r.w, r.h))).collect::<Vec<_>>()));
        assert!(!same_grid(&home, &home[..12]) && !same_grid(&[], &home));
    }

    const W: usize = 160;
    const H: usize = 346;

    /// Big icons, each with a pattern of its own, on a plain ground.
    fn icons(seed: usize, ground: u8, how_many: usize) -> Vec<u8> {
        let mut v = vec![ground; W * H];
        for i in 0..how_many {
            let (x0, y0) = (12 + (i % 3) * 48, 40 + i / 3 * 48);
            for (x, y) in (0..36).flat_map(|x| (0..36).map(move |y| (x, y))) {
                // a number without a pattern for each spot
                let z = ((x / 5 + y / 5 * 10 + i * 100 + seed * 10_000) as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                v[(y0 + y) * W + x0 + x] = 60 + ((z ^ (z >> 27)) % 180) as u8;
            }
        }
        v
    }

    fn t(v: &[u8]) -> Thumb<'_> {
        Thumb::from((v, W, H))
    }

    #[test]
    fn a_home_screen_without_names_is_known_by_its_icons() {
        let home = icons(1, 90, 15);
        let look = HomeLook::of(t(&home)).unwrap();
        assert!(look.is(t(&home)));
        // darker, a badge, and one widget that shows something else
        let mut later: Vec<u8> = home.iter().map(|p| (*p as f32 * 0.8) as u8).collect();
        for (x, y) in (0..40).flat_map(|x| (0..40).map(move |y| (x, y))) {
            later[(40 + y) * W + 10 + x] = ((x * y) % 251) as u8;
        }
        assert!(look.is(t(&later)), "{}", look.same(t(&later)));
        // other icons, black, one colour, an icon left of it, another size
        for other in [icons(4, 90, 15), vec![0; W * H], vec![90; W * H], icons(1, 90, 3)] {
            assert!(!look.is(t(&other)), "{}", look.same(t(&other)));
        }
        assert!(!look.is(Thumb::from((&home[..], H, W))));
    }

    #[test]
    fn a_picture_with_little_on_it_is_no_look() {
        assert!(HomeLook::of(t(&vec![90; W * H])).is_none() && HomeLook::of(t(&[1, 2, 3])).is_none());
        assert!(HomeLook::of(Thumb::from((&[][..], 0, 0))).is_none());
    }
}
