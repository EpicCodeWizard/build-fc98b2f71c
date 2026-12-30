//! `reveal`: shows the buttons behind a row, and presses none.

use super::*;

/// How far the wheel turns sideways over the row, in points. Measured: 52 open a row with one button, about 220 one with four, and
/// neither those nor 330 ever carried anything out or opened the row itself, in 48 tries. A finger does both: it carries out the first
/// thing where it ends near the side of the screen, and is a tap where nothing lies behind the row.
const TURN: f64 = 220.0;
/// A row that opened stays this far away, in points.
const OPEN: f32 = 40.0;

#[derive(Debug, PartialEq)]
enum After {
    Open,
    /// It slid back: nothing is behind it on that side.
    Shut,
    Gone,
    /// More than the row moved.
    Elsewhere,
}

/// What became of a row, by the texts before and after. `way`: the direction it was pushed, right positive.
fn after(row: &TextLine, before: &[TextLine], now: &[TextLine], way: f32, pt: f32) -> After {
    // cut off at the edge, only its far end can be read
    let part = |t: &str| row.text == t || t.chars().count() >= 3 && (row.text.ends_with(t) || row.text.starts_with(t));
    let level = |a: &Rect, b: &Rect| (a.center().1 - b.center().1).abs() < 12.0 * pt;
    // others that stayed where they were
    let rest: Vec<&TextLine> = before.iter().filter(|l| !level(&l.bounds, &row.bounds)).collect();
    let stayed = rest.iter().filter(|l| now.iter().any(|n| n.text == l.text && n.bounds.iou(&l.bounds) > 0.5)).count();
    if stayed * 10 < rest.len() * 7 {
        // the rows below it may have moved up into its place
        let known = rest.iter().filter(|l| now.iter().any(|n| n.text == l.text)).count();
        let gone = known * 10 >= rest.len() * 7 && !now.iter().any(|n| part(&n.text));
        return if gone { After::Gone } else { After::Elsewhere };
    }
    let mine: Vec<&TextLine> = now.iter().filter(|l| level(&l.bounds, &row.bounds)).collect();
    match mine.iter().find(|l| part(&l.text)) {
        Some(l) if l.text == row.text => {
            let moved = (l.bounds.center().0 - row.bounds.center().0) * way.signum();
            if moved >= OPEN * pt { After::Open } else { After::Shut }
        }
        Some(_) => After::Open,
        // it slid out of the picture as a whole, and something else stands there
        None if !mine.is_empty() => After::Open,
        None => After::Gone,
    }
}

impl Exec<'_> {
    pub(super) fn reveal(&mut self, target: &Target, side: Side, most: Duration) -> Result<()> {
        self.fine_enough()?;
        let s = self.locate(target, most, false)?;
        self.bare_place(s)?;
        let first = self.now()?;
        let pt = vision::point_scale(s.size.0, s.size.1);
        let before = self.lines(&first)?;
        let far = |l: &TextLine| (l.bounds.center().1 - s.p.1).abs();
        let Some(row) = before.iter().filter(|l| far(l) < 16.0 * pt).min_by(|a, b| far(a).total_cmp(&far(b))).cloned() else {
            return Err(nothing("No text in this row to tell what becomes of it".into()));
        };
        let (way, there) = if side == Side::Right { (-1.0, "right") } else { (1.0, "left") };
        let over = Spot { p: (s.size.0 as f32 * 0.5, row.bounds.center().1), size: s.size };
        self.basis = Some(Basis::Seen(first.clone()));
        let home = self.home_again();
        self.arrive_at(over)?;
        let p = over.point();
        // the wheel brings what lies further to that side
        self.may_open = home;
        self.input(true, move |h| h.roll(p, -way as f64 * TURN, 0.0))?;
        self.may_open = false;
        self.settle_for(self.pace.launch)?;
        self.park_aside(over)?;
        self.still_readable()?;
        let f = self.now()?;
        let now = self.lines(&f)?;
        let band = Rect::new(0.0, row.bounds.y - 4.0 * pt, s.size.0 as f32, row.bounds.h + 8.0 * pt);
        // where nothing looks different nothing moved, whatever was read this time
        let became = if self.looks_other(&first, &f, band, Rect::default()) { after(&row, &before, &now, way, pt) } else { After::Shut };
        match became {
            After::Open => {
                self.u.note_mouse(Mouse::Taken);
                let read: Vec<&str> = now.iter().filter(|l| (l.bounds.center().1 - row.bounds.center().1).abs() < 26.0 * pt && !before.iter().any(|b| b.text == l.text) && !row.text.contains(&l.text)).map(|l| l.text.as_str()).collect();
                let names = if read.is_empty() { "without words that can be read".into() } else { format!("'{}'", read.join("', '")) };
                self.notes.push(format!("Behind '{}' on the {there}: {names}. None was pressed", row.text));
                Ok(())
            }
            After::Shut if self.u.mouse() == Mouse::Taken => Err(refused(format!("The row '{}' has nothing behind it on the {there}. Nothing was pressed", row.text))),
            // a wheel that iOS doesn't listen to moves nothing either
            After::Shut => Err(refused(format!("The row '{}' did not move. It has nothing behind it on the {there}, or the iPhone doesn't take this PC's mouse just now. Nothing was pressed", row.text))),
            After::Gone => Err(unproven(format!("The row '{}' is gone. Something behind it may have been carried out. Look, and tell the user", row.text))),
            After::Elsewhere => Err(unproven("More than the row moved: this may be another page now. Look".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(rows: &[(&str, f32)]) -> Vec<TextLine> {
        rows.iter().enumerate().map(|(i, (t, x))| TextLine { text: t.to_string(), bounds: Rect::new(*x, 400.0 + 150.0 * i as f32, 200.0, 50.0), confidence: 1.0, words: Vec::new() }).collect()
    }

    #[test]
    fn what_became_of_the_row() {
        let a = page(&[("Milk", 60.0), ("Bread", 60.0), ("Eggs", 60.0), ("Salt", 60.0), ("Rice", 60.0)]);
        let see = |b: &[TextLine], way: f32| after(&a[1], &a, b, way, 3.0);
        let mut b = a.clone();
        assert_eq!(see(&b, -1.0), After::Shut);
        b[1].bounds.x -= 60.0;
        assert_eq!(see(&b, -1.0), After::Shut, "20 points are the end of the way back");
        b[1].bounds.x -= 200.0;
        assert_eq!(see(&b, -1.0), After::Open);
        assert_eq!(see(&b, 1.0), After::Shut, "the other way");
        // only its end can be read
        b[1].text = "ead".into();
        assert_eq!(see(&b, -1.0), After::Open);
        b.remove(1);
        assert_eq!(see(&b, -1.0), After::Gone);
        // the rows below moved up into its place
        let c = page(&[("Milk", 60.0), ("Eggs", 60.0), ("Salt", 60.0), ("Rice", 60.0)]);
        assert_eq!(see(&c, -1.0), After::Gone);
        assert_eq!(see(&page(&[("Beds", 60.0), ("Orchard", 60.0)]), 1.0), After::Elsewhere);
    }
}
