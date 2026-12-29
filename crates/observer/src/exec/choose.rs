//! `choose`: opens a menu and takes one entry of it, told from the page behind by being new.

use super::drag::LIFT_MOST;
use super::*;
use phone::{Axis, Grip};

/// For a menu to come after a tap: some are loaded first.
const COMES: Duration = Duration::from_millis(3000);
/// Screens of a long menu.
const SCREENS: u32 = 8;

/// The lines that weren't on the screen before, nor only moved.
fn new_lines(before: &[TextLine], now: &[TextLine]) -> Vec<TextLine> {
    now.iter().filter(|l| !before.iter().any(|b| b.text == l.text && b.bounds.iou(&l.bounds) > 0.3)).cloned().collect()
}

/// New lines that stand in one column, or row by row: the entries. A page that came instead fills the screen.
fn entries(new: &[TextLine], size: (u32, u32), pt: f32) -> Option<(Rect, Vec<TextLine>)> {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let v: Vec<&TextLine> = new.iter().filter(|l| l.bounds.y > h * 0.04).collect();
    let mut best: Vec<&TextLine> = Vec::new();
    for a in &v {
        // aligned left, right or in the middle
        for edge in [|r: &Rect| r.x, |r: &Rect| r.right(), |r: &Rect| r.center().0] {
            let c: Vec<&TextLine> = v.iter().filter(|b| (edge(&b.bounds) - edge(&a.bounds)).abs() < 8.0 * pt).copied().collect();
            if c.len() > best.len() {
                best = c;
            }
        }
    }
    best.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    // rows of one menu follow each other
    let gaps = best.windows(2).all(|p| p[1].bounds.y - p[0].bounds.bottom() < 70.0 * pt);
    let area = best.iter().fold(Rect::default(), |u, l| u.union(&l.bounds));
    (!best.is_empty() && gaps && area.w < 0.95 * w).then(|| (area, best.into_iter().cloned().collect()))
}

fn exact(text: &str, near: &[TextLine]) -> Vec<TextLine> {
    let q = TextQuery { text: text.into(), matching: TextMatch::Exact, ..TextQuery::default() };
    vision::find_all(near, &q).into_iter().filter_map(|m| near.iter().find(|l| l.bounds.contains(m.bounds.center())).cloned()).collect()
}

impl Exec<'_> {
    pub(super) fn choose(&mut self, target: &Target, path: &[String], hold: bool, most: Duration) -> Result<()> {
        self.fine_enough()?;
        let s = self.arrive(target, most)?;
        let first = self.now()?;
        let page = self.lines(&first)?;
        if hold { self.open_by_hold(s, &page)? } else { self.press_at(s, false, |h, p| h.tap(p, 1))? }
        let mut behind = page.clone();
        for (i, item) in path.iter().enumerate() {
            let (area, menu) = self.menu(&behind, item, i)?;
            let entry = self.entry(item, area, menu, &behind, s)?;
            behind = self.lines(&self.last.clone().ok_or_else(stale)?)?;
            self.press_at(entry, false, |h, p| h.tap(p, 1))?;
        }
        self.taken(path.last().map_or("", |p| p.as_str()), &first, &page)
    }

    /// Down until something new is there to read, then up without a move, or a menu takes the finger for a choice.
    fn open_by_hold(&mut self, s: Spot, page: &[TextLine]) -> Result<()> {
        let mut h = self.take_hold(s, Grip::card(Axis::Down))?;
        let end = Instant::now() + LIFT_MOST;
        loop {
            self.pump(Duration::from_millis(20))?;
            let f = self.now()?;
            let new = new_lines(page, &self.lines(&f)?);
            let came = entries(&new, size_of(&f), vision::point_scale(s.size.0, s.size.1)).is_some();
            if came || Instant::now() >= end {
                self.guided(&mut h, |h| h.wait(Duration::ZERO))?;
                let r = if came { h.lift_still() } else { h.lift() };
                r.map_err(|e| self.blame(e))?;
                return if came { Ok(()) } else { Err(refused(format!("No menu came within {} ms of holding. Nothing was chosen", LIFT_MOST.as_millis()))) };
            }
        }
    }

    /// The menu that came over `behind`, once it stands still.
    fn menu(&mut self, behind: &[TextLine], item: &str, depth: usize) -> Result<(Rect, Vec<TextLine>)> {
        let end = Instant::now() + COMES;
        loop {
            self.settle()?;
            self.still_readable()?;
            let f = self.now()?;
            let new = new_lines(behind, &self.lines(&f)?);
            if let Some(m) = entries(&new, size_of(&f), vision::point_scale(size_of(&f).0, size_of(&f).1)) {
                return Ok(m);
            }
            if Instant::now() >= end {
                let what = if depth == 0 { "No menu came" } else { "No further menu came" };
                return Err(unproven(format!("{what}, so '{item}' was not chosen. Look what the last tap did")));
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// The place of an entry, scrolling inside the menu if it is long. Without it the menu is closed again.
    fn entry(&mut self, item: &str, mut area: Rect, mut menu: Vec<TextLine>, behind: &[TextLine], opener: Spot) -> Result<Spot> {
        let mut all: Vec<String> = Vec::new();
        for n in 0..=SCREENS {
            all.extend(menu.iter().map(|l| l.text.clone()).filter(|t| !all.contains(t)).collect::<Vec<_>>());
            let f = self.now()?;
            match &exact(item, &menu)[..] {
                [one] => {
                    let s = Spot::of(one.bounds, &f);
                    self.basis = Some(Basis::Seen(f));
                    self.home_again();
                    self.arrive_at(s)?;
                    return Ok(s);
                }
                [] => {}
                more => {
                    let e = Error::new(Code::AmbiguousTarget, format!("{} entries are called '{item}'. The menu is open: tap one by `at`", more.len()));
                    return Err(Error { retryable: false, ..e });
                }
            }
            // a short one shows all it has
            if n == SCREENS || menu.len() < 5 {
                break;
            }
            let part = (area.h / size_of(&f).1 as f32 * 0.6) as f64;
            self.may_open = self.home_again();
            let moved = self.scroll(Direction::Down, part, Some(Spot::of(area, &f)), 20.0);
            self.still_readable()?;
            if !matches!(moved?, Moved::Yes) {
                break;
            }
            let f = self.now()?;
            let new = new_lines(behind, &self.lines(&f)?);
            let Some((a, m)) = entries(&new, size_of(&f), vision::point_scale(size_of(&f).0, size_of(&f).1)) else { break };
            (area, menu) = (a, m);
        }
        let closed = self.close_menu(area, &menu, opener)?;
        let e = refused(format!("'{item}' is not in this menu. Nothing was chosen{}", if closed { ", and the menu is closed again" } else { ". The menu is still open" }));
        Err(e.closest(all))
    }

    /// A tap beside it, on nothing that could answer. False: it is still there, or there was no such place.
    fn close_menu(&mut self, area: Rect, menu: &[TextLine], opener: Spot) -> Result<bool> {
        let f = self.now()?;
        let (w, h) = (size_of(&f).0 as f32, size_of(&f).1 as f32);
        let pt = vision::point_scale(size_of(&f).0, size_of(&f).1);
        let lines = self.lines(&f)?;
        let busy: Vec<Rect> = vision::elements(&f.planes(), &lines).into_iter().map(|e| e.bounds.grow(10.0 * pt)).chain([area.grow(40.0 * pt)]).collect();
        let free = |p: (f32, f32)| !busy.iter().any(|b| b.contains(p));
        // the opener itself only shuts it again
        let mut spots = vec![opener.p];
        spots.extend((3..9).flat_map(|y| [0.08, 0.92, 0.5].map(|x| (w * x, h * y as f32 * 0.1))));
        let own = area.grow(40.0 * pt);
        let Some(p) = spots.into_iter().enumerate().find(|(i, p)| if *i == 0 { !own.contains(*p) } else { free(*p) }).map(|x| x.1) else { return Ok(false) };
        self.basis = Some(Basis::Seen(f.clone()));
        let s = Spot { p, size: size_of(&f) };
        self.home_again();
        self.arrive_at(s)?;
        self.press_at(s, false, |h, p| h.tap(p, 1))?;
        self.settle()?;
        self.still_readable()?;
        let f = self.now()?;
        let now = self.lines(&f)?;
        Ok(!menu.iter().any(|m| now.iter().any(|l| l.text == m.text && l.bounds.iou(&m.bounds) > 0.5)))
    }

    /// The menu is gone, or the entry did not take.
    fn taken(&mut self, item: &str, first: &Frame, page: &[TextLine]) -> Result<()> {
        let menu = self.last.clone().ok_or_else(stale)?;
        let was = new_lines(page, &self.lines(&menu)?);
        let end = Instant::now() + COMES;
        loop {
            self.settle()?;
            self.still_readable()?;
            let f = self.now()?;
            let now = self.lines(&f)?;
            let left = was.iter().filter(|m| now.iter().any(|l| l.text == m.text && l.bounds.iou(&m.bounds) > 0.5)).count();
            if left * 2 < was.len().max(1) {
                let same = !differs(&**first, &*f, &self.path);
                self.notes.push(if same { format!("'{item}' was tapped and the menu closed. Nothing else on the screen changed: it may have been chosen before") } else { format!("'{item}' was chosen") });
                return Ok(());
            }
            if Instant::now() >= end {
                return Err(unproven(format!("'{item}' was tapped, but the menu is still there. It may be one that can't be chosen now. Look")));
            }
            self.pump(Duration::from_millis(50))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1284, 2778);

    fn line(t: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine { text: t.into(), bounds: Rect::new(x, y, w, 50.0), confidence: 1.0, words: Vec::new() }
    }

    #[test]
    fn only_what_is_new_belongs_to_the_menu() {
        let page = [line("Date", 60.0, 900.0, 120.0), line("Sort", 1000.0, 300.0, 120.0)];
        let now = [line("Date", 60.0, 900.0, 120.0), line("Sort", 1000.0, 300.0, 120.0), line("Name", 700.0, 420.0, 150.0), line("Date", 700.0, 550.0, 120.0), line("Size", 700.0, 680.0, 110.0)];
        let (area, menu) = entries(&new_lines(&page, &now), SIZE, 3.0).unwrap();
        assert_eq!(menu.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["Name", "Date", "Size"]);
        assert!(area.x == 700.0 && area.bottom() == 730.0);
        assert_eq!(exact("Date", &menu)[0].bounds.x, 700.0);
        // part of an entry is another entry
        assert!(exact("Da", &menu).is_empty());
    }

    #[test]
    fn a_right_to_left_menu_lines_up_on_its_right() {
        let new = [line("الاسم", 500.0, 420.0, 150.0), line("التاريخ", 420.0, 550.0, 230.0), line("الحجم", 520.0, 680.0, 130.0)];
        assert_eq!(entries(&new, SIZE, 3.0).unwrap().1.len(), 3);
    }

    #[test]
    fn nothing_new_is_no_menu() {
        assert!(entries(&[], SIZE, 3.0).is_none());
        // the clock went on
        assert!(entries(&[line("9:42", 100.0, 60.0, 90.0)], SIZE, 3.0).is_none());
    }
}
