//! How far a page moved between two readings of it, told by its lines, with everything that speaks against a distance
//! counted as well. A distance is only believed when no other explains the lines as well.

use vision::{TextLine, similarity};

/// A line of text along the way a page moves. `at` is its middle on that way, `size` its length there.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub key: String,
    pub text: String,
    /// From and to, across the way.
    pub across: (f32, f32),
    pub at: f32,
    pub size: f32,
}

impl Item {
    pub fn of(l: &TextLine, upright: bool) -> Item {
        let b = l.bounds;
        let (across, at, size) = if upright { ((b.x, b.right()), b.center().1, b.h) } else { ((b.y, b.bottom()), b.center().0, b.w) };
        Item { key: key(&l.text), text: l.text.clone(), across, at, size }
    }

    /// Lines of the same column begin, end or are centred at the same place.
    pub fn in_line(&self, o: &Item) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() < 0.8 * thick(self).max(thick(o));
        let mid = |i: &Item| (i.across.0 + i.across.1) / 2.0;
        near(self.across.0, o.across.0) || near(self.across.1, o.across.1) || near(mid(self), mid(o))
    }

    fn overlaps(&self, o: &Item) -> bool {
        self.across.0 < o.across.1 && o.across.0 < self.across.1
    }
}

/// A line's height, whichever way the page moves: the shorter side.
fn thick(i: &Item) -> f32 {
    i.size.min(i.across.1 - i.across.0).max(1.0)
}

/// Letters the reader mixes up are one. A text without letters or digits stays as it is.
pub fn key(s: &str) -> String {
    let k: String = s
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'i' | '1' | '|' => 'l',
            '0' => 'o',
            c => c,
        })
        .collect();
    if k.is_empty() { s.split_whitespace().collect() } else { k }
}

/// "Row 11" is another row than "Row 12", however alike they look.
pub fn digits(s: &str) -> String {
    s.chars().filter(|c| c.is_numeric()).collect()
}

#[derive(Clone, Debug)]
pub struct Fit {
    /// A line now at `y` stood at `y + off`.
    pub off: f32,
    /// Lines that are the same there, and how many rows they stand in.
    pub good: usize,
    pub rows: usize,
    /// Lines that differ by a letter or two.
    near: usize,
    /// Another line stands there, or none.
    against: usize,
    /// Lines whose text is there only once in their column, before and now.
    pub single: usize,
    letters: usize,
}

impl Fit {
    fn points(&self) -> f32 {
        self.good as f32 + 0.5 * self.near as f32
    }

    pub fn quality(&self) -> f32 {
        self.points() / (self.good + self.near + self.against).max(1) as f32
    }
}

/// Where both readings can be trusted: every line `old` had in `known` is in it, and every line now in `window` in `new`.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub known: (f32, f32),
    pub window: (f32, f32),
}

fn within(r: (f32, f32), at: f32) -> bool {
    at >= r.0 && at <= r.1
}

/// All distances that at least one line speaks for, the best one first.
pub fn fits(old: &[Item], new: &[Item], range: Range, tol: f32) -> Vec<Fit> {
    let mut d: Vec<f32> = new.iter().flat_map(|n| old.iter().filter(move |o| o.key == n.key && o.in_line(n)).map(move |o| o.at - n.at)).collect();
    d.sort_by(f32::total_cmp);
    let mut out: Vec<Fit> = Vec::new();
    let mut i = 0;
    while i < d.len() {
        let n = d[i..].iter().take_while(|v| **v - d[i] <= 2.0 * tol).count();
        out.push(judge(old, new, range, d[i + n / 2], tol));
        i += n;
    }
    out.sort_by(|a, b| b.points().total_cmp(&a.points()).then(b.quality().total_cmp(&a.quality())));
    out
}

fn judge(old: &[Item], new: &[Item], range: Range, off: f32, tol: f32) -> Fit {
    let mut f = Fit { off, good: 0, rows: 0, near: 0, against: 0, single: 0, letters: 0 };
    let mut used = vec![false; old.len()];
    let mut rows: Vec<f32> = Vec::new();
    for n in new.iter().filter(|n| within(range.window, n.at)) {
        let place = n.at + off;
        let same = (0..old.len()).filter(|&i| !used[i] && old[i].key == n.key && (old[i].at - place).abs() <= 1.5 * tol && old[i].in_line(n)).min_by(|&a, &b| (old[a].at - place).abs().total_cmp(&(old[b].at - place).abs()));
        if let Some(i) = same {
            used[i] = true;
            f.good += 1;
            f.letters += n.key.chars().count();
            if old.iter().filter(|o| o.key == n.key && o.in_line(n)).count() == 1 && new.iter().filter(|o| o.key == n.key && o.in_line(n)).count() == 1 {
                f.single += 1;
            }
            if !rows.iter().any(|r| (r - n.at).abs() < n.size * 0.6) {
                rows.push(n.at);
            }
            continue;
        }
        if !within(range.known, place) {
            continue;
        }
        let there = (0..old.len()).find(|&i| !used[i] && (old[i].at - place).abs() < 0.6 * old[i].size.min(n.size) && old[i].overlaps(n));
        match there {
            Some(i) => {
                used[i] = true;
                if digits(&old[i].text) == digits(&n.text) && similarity(&old[i].text, &n.text) >= 0.6 { f.near += 1 } else { f.against += 1 }
            }
            None => f.against += 1,
        }
    }
    f.against += old.iter().zip(&used).filter(|(o, u)| !**u && within(range.window, o.at - off) && within(range.known, o.at)).count();
    f.rows = rows.len();
    f
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The one distance that explains the lines.
    At(f32),
    /// Several explain them as well: rows that look alike.
    Alike(Vec<f32>),
    None,
}

/// `hint`: what the wheel was asked for, as an offset. A wheel that went far from that needs better witnesses.
pub fn decide(v: &[Fit], hint: Option<f32>, tol: f32) -> Verdict {
    let good = |f: &Fit| {
        let far = hint.is_some_and(|h| (f.off - h).abs() > 0.35 * h.abs().max(40.0 * tol));
        f.quality() >= 0.6 && if far { f.single >= 3 } else { f.rows >= 3 || f.rows == 2 && f.single >= 2 && f.letters >= 8 }
    };
    let Some(best) = v.iter().find(|f| good(f)) else { return Verdict::None };
    let mut others: Vec<f32> = v.iter().filter(|f| (f.off - best.off).abs() > 3.0 * tol && f.rows >= 2 && f.quality() >= (best.quality() - 0.25).max(0.6) && f.good * 5 >= best.good * 2).map(|f| f.off).collect();
    if others.is_empty() {
        return Verdict::At(best.off);
    }
    others.insert(0, best.off);
    Verdict::Alike(others)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(t: &str, at: f32) -> Item {
        Item { key: key(t), text: t.into(), across: (20.0, 20.0 + 10.0 * t.len() as f32), at, size: 20.0 }
    }

    const ALL: Range = Range { known: (0.0, 1000.0), window: (0.0, 1000.0) };

    fn told(old: &[(&str, f32)], new: &[(&str, f32)], window: f32) -> Verdict {
        let v = |x: &[(&str, f32)]| x.iter().map(|(t, y)| item(t, *y)).collect::<Vec<_>>();
        decide(&fits(&v(old), &v(new), Range { window: (0.0, window), ..ALL }, 3.0), None, 3.0)
    }

    #[test]
    fn one_distance_or_none() {
        let old = [("Apple", 700.0), ("Pear", 760.0), ("Plum", 820.0), ("Fig", 880.0)];
        assert_eq!(told(&old, &[("Apple", 100.0), ("Pear", 160.0), ("Plum", 220.0), ("Fig", 280.0), ("Lime", 340.0)], 900.0), Verdict::At(600.0));
        // one slip of the reader changes nothing
        assert_eq!(told(&old, &[("Apple", 101.0), ("Peor", 160.0), ("Plum", 220.0), ("Fig", 279.0)], 900.0), Verdict::At(600.0));
        assert_eq!(told(&old, &[("Lime", 100.0), ("Kiwi", 160.0)], 900.0), Verdict::None);
    }

    #[test]
    fn neighbouring_numbers_are_no_match() {
        let old: Vec<(String, f32)> = (10..20).map(|i| (format!("Row {i}"), i as f32 * 60.0 - 500.0)).collect();
        let new: Vec<(String, f32)> = (15..25).map(|i| (format!("Row {i}"), i as f32 * 60.0 - 800.0)).collect();
        let v = |x: &[(String, f32)]| x.iter().map(|(t, y)| item(t, *y)).collect::<Vec<_>>();
        let f = fits(&v(&old), &v(&new), Range { known: (0.0, 660.0), window: (0.0, 660.0) }, 3.0);
        assert_eq!(decide(&f, None, 3.0), Verdict::At(300.0));
    }

    #[test]
    fn rows_that_look_alike_are_not_counted_by_guessing() {
        let rows = |from: f32| (0..10).map(|i| item("OK", from + 60.0 * i as f32)).collect::<Vec<_>>();
        let f = fits(&rows(100.0), &rows(80.0), Range { known: (0.0, 700.0), window: (0.0, 700.0) }, 3.0);
        assert!(matches!(decide(&f, None, 3.0), Verdict::Alike(v) if v.len() >= 2));
    }
}
