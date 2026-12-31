//! Whether a page is still the one that the user said yes on: nothing stands on it that wasn't there, but what we typed in our own
//! field. In doubt it isn't: another question costs less than a message to somebody else.

use std::sync::Arc;

use vision::{Rect, TextLine, Thumb};

/// The bar of the clock and that of the title under it, in points. What moves up goes away beneath them.
const TITLE: f32 = 110.0;
/// A reader sets the same line a little higher or further left. In points.
const SLACK: f32 = 8.0;
/// So many letters are no chance: a part of a typed line that wrapped.
const PART: usize = 8;
/// Fewer lines without a title tell nothing: two empty chats both say "Today".
const FEW: usize = 4;
/// From one line to the next, in heights of its letters.
const LINE: f32 = 1.8;
/// A change of the picture that is smaller is no other picture: a caret. In points.
const SMALL: f32 = 12.0;
/// Grey levels between two places without anything on them.
const GROUND: u8 = 12;

/// What can be read on it and where, and how it looks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Here {
    /// From top to bottom.
    lines: Vec<Line>,
    size: (f32, f32),
    /// Below it is the keyboard.
    bottom: f32,
    pt: f32,
    /// One of the lines is its title, or whom it is for.
    named: bool,
    /// Our pointer as far as it can reach, and clocks: they change by themselves.
    alive: Vec<Rect>,
    look: Arc<Vec<u8>>,
    cells: (usize, usize),
}

type Line = (String, Rect);

/// How a page was seen.
pub(crate) struct Sheet<'t> {
    pub lines: &'t [TextLine],
    pub size: (f32, f32),
    pub pt: f32,
    pub bottom: f32,
    pub named: bool,
    pub pointer: Option<Rect>,
    pub look: Thumb<'t>,
}

/// What we did to it since.
#[derive(Clone, Copy, Default)]
pub(crate) struct Ours<'t> {
    /// The line that was typed, read as the page is. `secret`: a field can show dots for it.
    pub typed: Option<&'t str>,
    pub secret: bool,
    /// Where the line before it stands.
    pub at: Option<Rect>,
    /// The field it went into.
    pub field: Option<Rect>,
    /// One Return.
    pub returned: bool,
}

/// It is the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Same {
    /// The end of the line that was typed last.
    pub at: Option<Rect>,
    /// 0, or less: the page went up.
    pub moved: f32,
}

impl Here {
    /// `alike` makes one text of what the reader takes for the same.
    pub fn of(s: Sheet, alike: &dyn Fn(&str) -> String) -> Here {
        let bar = bar(s.size);
        let clock = |l: &&TextLine| crate::approval::is_clock(&l.text);
        let shows = |l: &&TextLine| l.bounds.center().1 > bar && l.bounds.center().1 < s.bottom && !clock(l);
        let alive = s.lines.iter().filter(clock).map(|l| l.bounds.grow(SLACK * s.pt)).chain(s.pointer).collect();
        let mut lines: Vec<_> = s.lines.iter().filter(shows).map(|l| (alike(&l.text), l.bounds)).filter(|l| !l.0.is_empty()).collect();
        lines.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        Here { lines, size: s.size, bottom: s.bottom, pt: s.pt, named: s.named, alive, look: Arc::new(s.look.px.to_vec()), cells: (s.look.width, s.look.height) }
    }

    /// There is enough on it to know it again.
    pub fn tells(&self) -> bool {
        self.is_enough(self.lines.len())
    }

    fn is_enough(&self, n: usize) -> bool {
        n >= if self.named { 1 } else { FEW }
    }

    /// Which lines show the one that was typed. It can wrap.
    fn shows(&self, o: &Ours) -> Vec<bool> {
        let Some(t) = o.typed else { return vec![false; self.lines.len()] };
        let mut above: Option<Line> = None;
        self.lines
            .iter()
            .map(|(text, r)| {
                let over = above.as_ref().filter(|a| r.y - a.1.bottom() < r.h && (r.x - a.1.x).abs() < SLACK * self.pt).map_or("", |a| &a.0);
                let part = text.chars().count() >= PART && t.contains(text.as_str()) || !over.is_empty() && t.contains(&format!("{over}{text}"));
                let has = t == text || part || o.secret && text.chars().all(|c| "\u{2022}\u{25cf}\u{b7}*.".contains(c));
                if has {
                    above = Some((format!("{over}{text}"), *r));
                }
                has
            })
            .collect()
    }

    /// Err: `now` is another page, or it can't be told, and why.
    pub fn is_still(&self, now: &Here, o: &Ours) -> Result<Same, &'static str> {
        self.compare(now, o).inspect_err(|why| crate::debug::note("page", serde_json::json!({ "another": why })))
    }

    fn compare(&self, now: &Here, o: &Ours) -> Result<Same, &'static str> {
        if self.size != now.size {
            return Err("turned");
        }
        let slack = SLACK * self.pt;
        let there = |a: &Line, b: &Line, d: f32| (a.1.x - b.1.x).abs() < slack && (b.1.y - a.1.y - d).abs() < slack;
        // our letters can go on in a line that was there
        let longer = |a: &Line, b: &Line| o.typed.is_some_and(|t| b.0.strip_prefix(&a.0) == Some(t));
        let at = |a: &Line, b: &Line, d: f32| there(a, b, d) && (a.0 == b.0 || longer(a, b));
        let shows = now.shows(o);
        // the lines that came or grew by our letters, if the page went up by `d`
        let ours = |d: f32| -> Vec<Rect> {
            let was = |b: &Line| self.lines.iter().any(|a| a.0 == b.0 && (there(a, b, 0.0) || there(a, b, d)));
            let grew = |b: &Line| self.lines.iter().any(|a| longer(a, b) && (there(a, b, 0.0) || there(a, b, d)));
            now.lines.iter().zip(&shows).filter(|(b, s)| !was(b) && (**s || grew(b))).map(|(b, _)| b.1).collect()
        };
        let tall = |v: &[Rect]| {
            v.iter().chain(&o.at).map(|r| r.h).reduce(f32::max).unwrap_or_else(|| {
                let mut h: Vec<f32> = self.lines.iter().map(|l| l.1.h).collect();
                h.sort_by(f32::total_cmp);
                h.get(h.len() / 2).copied().unwrap_or_default()
            })
        };
        // up, by no more than our own lines need, and not on the word of one line
        let movers = |d: f32| self.lines.iter().filter(|a| now.lines.iter().any(|b| at(a, b, d))).count();
        let ways = self.lines.iter().flat_map(|a| now.lines.iter().filter(|b| a.0 == b.0).map(|b| b.1.y - a.1.y));
        let ways = ways.filter(|d| {
            let v = ours(*d);
            *d <= -slack && -d <= (v.len() + o.returned as usize) as f32 * LINE * tall(&v) + slack
        });
        let moved = ways.map(|d| (movers(d), d)).filter(|m| m.0 >= 2).max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))).map_or(0.0, |m| m.1);
        // or down, but only what stands below our letters, or below a line that stays if there are none
        let typed_at = |b: &Line| shows[now.lines.iter().position(|l| l == b).unwrap_or_default()];
        let own = now.lines.iter().rev().find(|b| typed_at(b) && !self.lines.iter().any(|a| there(a, b, 0.0) && a.0 == b.0)).map(|b| b.1.y).or(o.at.map(|a| a.y));
        let sinks = |a: &Line, d: f32| d > 0.0 && !now.lines.iter().any(|b| at(a, b, 0.0)) && now.lines.iter().any(|b| at(a, b, d));
        let first = |d: f32| self.lines.iter().filter(|a| sinks(a, d)).map(|a| a.1.y).fold(f32::MAX, f32::min);
        let has_a_place = |d: f32| match own {
            Some(y) => first(d) + d > y + slack,
            None => self.lines.iter().any(|a| a.1.y > TITLE * self.pt && a.1.y < first(d) && now.lines.iter().any(|b| at(a, b, 0.0))),
        };
        let falls = self.lines.iter().flat_map(|a| now.lines.iter().filter(|b| a.0 == b.0).map(|b| b.1.y - a.1.y)).filter(|d| {
            let v = ours(0.0);
            *d > slack && *d <= (v.len().saturating_sub(1) + o.returned as usize) as f32 * LINE * tall(&v) + slack
        });
        let falls = falls.map(|d| (self.lines.iter().filter(|a| sinks(a, d)).count(), d)).filter(|m| moved == 0.0 && m.0 >= 2 && has_a_place(m.1));
        let down = falls.max_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1))).map_or(0.0, |m| m.1);
        let from = first(down);
        let fits = |a: &Line, b: &Line| at(a, b, 0.0) || at(a, b, moved) || down > 0.0 && a.1.y >= from && at(a, b, down);
        // what is new is ours
        if now.lines.iter().zip(&shows).any(|(b, s)| !s && !self.lines.iter().any(|a| fits(a, b))) {
            return Err("new text");
        }
        let typed = ours(moved);
        // and what is gone went out at the top with the others, or was the prompt of our field
        let stays: Vec<Rect> = self.lines.iter().filter(|a| now.lines.iter().any(|b| at(a, b, 0.0))).map(|a| a.1).collect();
        // at the bottom, beneath the keyboard, if they went down
        let under = |r: &Rect| down > 0.0 && r.y >= from && r.bottom() + down > now.bottom - slack;
        let out = |r: &Rect| under(r) || moved < 0.0 && r.y + moved < stays.iter().filter(|b| b.y < r.y).map(|b| b.bottom()).fold(TITLE * self.pt, f32::max);
        let prompt = |r: &Rect| typed.iter().any(|t| !t.grow(4.0 * self.pt).intersect(r).is_empty());
        let gone: Vec<Rect> = self.lines.iter().filter(|a| !now.lines.iter().any(|b| fits(a, b))).map(|a| a.1).collect();
        if gone.iter().any(|r| !out(r) && !prompt(r)) {
            return Err("a line is gone");
        }
        // nothing passes anything else
        let mut low = f32::MIN;
        for b in self.lines.iter().filter_map(|a| now.lines.iter().filter(|b| fits(a, b)).max_by(|p, q| p.1.y.total_cmp(&q.1.y))) {
            if b.1.y < low - slack {
                return Err("another order");
            }
            low = low.max(b.1.y);
        }
        if !self.is_enough(self.lines.len() - gone.len()) {
            return Err("too little text");
        }
        let end = typed.last().copied();
        if o.typed.is_some() {
            let Some(b) = end else { return Err("the letters aren't seen") };
            if let Some(a) = o.at
                && !now.below(&Rect { y: a.y + moved, ..a }, &b, &typed, o.field)
            {
                return Err("another field");
            }
        }
        // where the page went up the picture can't tell, and two lines or more have; if it went down, it can above them
        if moved == 0.0 {
            let rows = typed.iter().chain(&o.at);
            // a bullet or a number stands before the letters. After them a button can come up, and that counts
            let next = if o.typed.is_none() && o.returned { LINE * tall(&typed) } else { 0.0 };
            let before = rows.clone().map(|r| Rect::new(0.0, r.y - slack, r.x, r.h + next + 2.0 * slack));
            let own = rows.chain(&gone).map(|r| r.grow(slack)).chain(before).chain(o.field.map(|f| f.grow(slack)));
            let own: Vec<Rect> = own.chain(self.alive.iter().chain(&now.alive).copied()).collect();
            if self.differs(now, &own, (down > 0.0).then_some((from, down))) {
                return Err("another picture");
            }
        }
        Ok(Same { at: end.or(o.at.map(|a| Rect { y: a.y + moved, ..a })), moved })
    }

    /// The picture, somewhere else than in `but`. `opened`: from there on it went down by so much, and what opened is empty.
    fn differs(&self, now: &Here, but: &[Rect], opened: Option<(f32, f32)>) -> bool {
        let (w, n) = self.cells;
        if self.cells != now.cells || self.look.len() < w * n || now.look.len() < w * n {
            return true;
        }
        // taken out before the changes are put together
        let without = |h: &Here| {
            let mut px = h.look[..w * n].to_vec();
            let cell = |v: f32, most: usize| (v / 8.0).clamp(0.0, most as f32) as usize;
            for r in but {
                for y in cell(r.y, n)..cell(r.bottom() + 8.0, n) {
                    px[y * w + cell(r.x, w)..y * w + cell(r.right() + 8.0, w)].fill(0);
                }
            }
            px
        };
        let (mut a, b) = (without(self), without(now));
        let (bar, mut bottom, small) = (bar(self.size), self.bottom.min(now.bottom), SMALL * self.pt);
        if let Some((from, by)) = opened {
            let (end, by_rows) = ((((from + by) / 8.0) as usize).min(n), (by / 8.0).round() as usize);
            let other = |y: usize| (0..w).any(|x| a[y * w + x] != 0 && b[y * w + x] != 0 && a[y * w + x].abs_diff(b[y * w + x]) >= GROUND);
            // what goes down begins above the first line of it, with the lower edge of a field
            let top = ((bar / 8.0) as usize + 1..(from / 8.0) as usize).find(|y| other(*y)).unwrap_or((from / 8.0) as usize);
            if top == 0 {
                return true;
            }
            // what opened is as the row right above it, or as most of that is
            let above = now.look[(top - 1) * w..top * w].to_vec();
            let mut most = above.clone();
            most.sort_unstable();
            let ground = most[w / 2];
            let was = a.clone();
            for y in top..end {
                for x in 0..w {
                    let c = b[y * w + x];
                    let moved = (y >= top + by_rows).then(|| was[(y - by_rows) * w + x]);
                    a[y * w + x] = match moved {
                        _ if c == 0 => 0,
                        Some(0) => c,
                        Some(m) => m,
                        None if c.abs_diff(ground) < GROUND => c,
                        None => above[x],
                    };
                }
            }
            a[end * w..].copy_from_slice(&b[end * w..]);
            bottom = bottom.min(from + by);
        }
        vision::changed_boxes((&a[..], w, n).into(), (&b[..], w, n).into()).iter().any(|r| {
            let other = r.bottom() > bar && r.y < bottom && r.w > small && r.h > small;
            if other {
                crate::debug::note("page", serde_json::json!({ "differs at": [r.x, r.y, r.w, r.h], "of": [self.size.0, self.size.1] }));
            }
            other
        })
    }

    /// The letters that end at `b` went where those at `a` did, further down, and nothing of the page lies between.
    fn below(&self, a: &Rect, b: &Rect, typed: &[Rect], field: Option<Rect>) -> bool {
        let slack = SLACK * self.pt;
        let aligned = (a.x - b.x).abs() < slack || (a.center().0 - b.center().0).abs() < slack;
        let between = |r: &Rect| !typed.contains(r) && r.y > a.y + slack && r.bottom() < b.bottom() - slack && r.x < b.right().max(a.right()) && r.right() > a.x.min(b.x);
        // a tall one that scrolls has taken the line above out of view
        let within = field.is_none_or(|f| a.center().1 > f.y || f.h > 100.0 * self.pt);
        aligned && within && b.y > a.y - slack && !self.lines.iter().any(|l| between(&l.1))
    }
}

/// The lower end of the bar with the clock.
fn bar(size: (f32, f32)) -> f32 {
    if size.1 > size.0 { 0.05 * size.1 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    type At = (&'static str, f32, f32);

    /// 400 by 800, all of one grey but for a dark picture of 80 by 80.
    fn sheet(v: &[At], named: bool, dark: Option<(usize, usize)>) -> Here {
        let lines: Vec<_> = v.iter().map(|(t, x, y)| TextLine { text: (*t).into(), bounds: Rect::new(*x, *y, 10.0 * t.len() as f32, 20.0), confidence: 1.0, words: Vec::new() }).collect();
        let mut px = vec![200u8; 50 * 100];
        if let Some((x, y)) = dark {
            (y..y + 10).for_each(|r| px[r * 50 + x..r * 50 + x + 10].fill(20));
        }
        Here::of(Sheet { lines: &lines, size: (400.0, 800.0), pt: 1.0, bottom: 700.0, named, pointer: None, look: (&px[..], 50, 100).into() }, &|s| s.replace(' ', ""))
    }

    fn page(v: &[At]) -> Here {
        sheet(v, true, None)
    }

    fn still(a: &[At], b: &[At], typed: Option<&str>, returned: bool) -> Result<f32, &'static str> {
        let typed = typed.map(|t| t.replace(' ', ""));
        page(a).is_still(&page(b), &Ours { typed: typed.as_deref(), returned, ..Ours::default() }).map(|s| s.moved)
    }

    const CHAT: [At; 4] = [("Ann", 180.0, 60.0), ("See you at eight", 20.0, 200.0), ("Bring the keys", 20.0, 240.0), ("Notes", 20.0, 650.0)];

    #[test]
    fn the_same_page_with_what_we_typed() {
        assert_eq!(still(&CHAT, &CHAT, None, false), Ok(0.0));
        assert_eq!(still(&CHAT, &CHAT, None, true), Ok(0.0));
        let mut b = CHAT.to_vec();
        b.insert(3, ("one", 20.0, 280.0));
        assert_eq!(still(&CHAT, &b, Some("one"), false), Ok(0.0));
        assert_eq!(still(&CHAT, &b, Some("two"), false), Err("new text"));
        assert_eq!(still(&CHAT, &b, None, false), Err("new text"));
        // moved up by the new line
        let b = [CHAT[0], ("See you at eight", 20.0, 170.0), ("Bring the keys", 20.0, 210.0), ("one", 20.0, 250.0), CHAT[3]];
        assert_eq!(still(&CHAT, &b, Some("one"), false), Ok(-30.0));
        // the first of them is gone beneath the title
        let a = [CHAT[0], ("See you at eight", 20.0, 120.0), ("Bring the keys", 20.0, 240.0), ("The door is green", 20.0, 280.0)];
        let b = [CHAT[0], ("Bring the keys", 20.0, 210.0), ("The door is green", 20.0, 250.0), ("one", 20.0, 280.0)];
        assert_eq!(still(&a, &b, Some("one"), false), Ok(-30.0));
        // a long line wraps
        let b = [CHAT[0], CHAT[1], CHAT[2], ("we could meet at the", 20.0, 300.0), ("lake", 20.0, 325.0), CHAT[3]];
        assert_eq!(still(&CHAT, &b, Some("we could meet at the lake"), false), Ok(0.0));
        assert_eq!(still(&CHAT, &b, Some("we could meet at the"), false), Err("new text"));
    }

    #[test]
    fn a_move_needs_two_lines_and_a_reason() {
        // a Return is one line and no more
        let up = |d: f32| [CHAT[0], ("See you at eight", 20.0, 200.0 - d), ("Bring the keys", 20.0, 240.0 - d), CHAT[3]];
        assert_eq!(still(&CHAT, &up(30.0), None, true), Ok(-30.0));
        assert!(still(&CHAT, &up(30.0), None, false).is_err());
        assert!(still(&CHAT, &up(80.0), None, true).is_err());
        assert!(still(&CHAT, &up(-30.0), None, true).is_err(), "down");
        // down: only what stands below our letters, or below a line that stays
        let form = [CHAT[0], ("What happened", 20.0, 150.0), ("Where", 20.0, 250.0), ("Garden", 20.0, 290.0)];
        let grown = |d: f32| [form[0], form[1], ("Where", 20.0, 250.0 + d), ("Garden", 20.0, 290.0 + d)];
        assert_eq!(still(&form, &grown(26.0), None, true), Ok(0.0));
        assert!(still(&form, &grown(26.0), None, false).is_err());
        assert!(still(&form, &grown(80.0), None, true).is_err());
        assert!(still(&form, &[form[0], form[1], ("Where", 20.0, 276.0), form[3]], None, true).is_err(), "one line alone");
        assert!(still(&form, &[form[0], ("What happened", 20.0, 176.0), ("Where", 20.0, 276.0), ("Garden", 20.0, 316.0)], None, true).is_err(), "all of it");
        let typed = |w: f32| vec![form[0], ("What happened", 20.0, w), ("one", 20.0, 200.0), ("Where", 20.0, 276.0), ("Garden", 20.0, 316.0)];
        assert_eq!(still(&form, &typed(150.0), Some("one"), true), Ok(0.0));
        assert!(still(&form, &typed(176.0), Some("one"), true).is_err(), "above our letters");
        // one line alone
        assert!(still(&CHAT, &[CHAT[0], CHAT[1], ("Bring the keys", 20.0, 215.0), CHAT[3]], None, true).is_err());
        // it slides away, and something else stands there
        for r in [false, true] {
            assert!(still(&[("Garden", 160.0, 60.0), ("Continue", 20.0, 300.0)], &[("Garden", 160.0, 60.0), ("Send to all 340 members?", 20.0, 250.0), ("Continue", 20.0, 500.0)], None, r).is_err());
            assert!(still(&[("Garden", 160.0, 60.0), ("Continue", 20.0, 600.0)], &[("Garden", 160.0, 60.0), ("Continue", 20.0, 150.0), ("To all", 20.0, 300.0), ("340 members", 20.0, 340.0)], None, r).is_err());
        }
    }

    #[test]
    fn another_page_of_the_same_look() {
        let b = [CHAT[0], ("Dinner is at nine", 20.0, 200.0), CHAT[2], CHAT[3]];
        assert!(still(&CHAT, &b, None, true).is_err());
        assert!(still(&CHAT, &b, Some("one"), true).is_err());
        // one line more, one less, and nothing to read
        assert_eq!(still(&CHAT[1..], &CHAT, None, false), Err("new text"));
        assert_eq!(still(&CHAT, &CHAT[1..], None, false), Err("a line is gone"));
        assert_eq!(still(&[], &[], None, false), Err("too little text"));
        // a few words that many pages have
        for (n, told) in [(1, false), (3, false), (4, true)] {
            let p = sheet(&CHAT[..n], false, None);
            assert_eq!((p.tells(), p.is_still(&p, &Ours::default()).is_ok()), (told, told), "{n}");
        }
        assert!(page(&CHAT[..1]).tells());
        // the same words and another picture
        let (a, b) = (sheet(&CHAT, true, Some((20, 45))), sheet(&CHAT, true, Some((30, 60))));
        assert!(a.is_still(&a, &Ours::default()).is_ok());
        assert_eq!(a.is_still(&b, &Ours::default()), Err("another picture"));
        assert_eq!(a.is_still(&page(&CHAT), &Ours::default()), Err("another picture"));
    }

    #[test]
    fn what_opens_is_empty_and_a_bullet_stands_before_the_letters() {
        let v = [CHAT[0], ("What happened", 20.0, 150.0), ("Where", 20.0, 250.0), ("Garden", 20.0, 290.0)];
        let w = [v[0], v[1], ("Where", 20.0, 276.0), ("Garden", 20.0, 316.0)];
        let ret = Ours { returned: true, ..Ours::default() };
        assert!(sheet(&v, true, None).is_still(&sheet(&w, true, None), &ret).is_ok());
        // a picture where the page opened, and one above it
        for y in [25, 31] {
            assert!(sheet(&v, true, None).is_still(&sheet(&w, true, Some((10, y))), &ret).is_err(), "{y}");
        }
        // 80 wide: on the left of our letters, and on the right of them
        let old = sheet(&CHAT, true, None);
        for (x, dark, ok) in [(120.0, 2, true), (20.0, 30, false)] {
            let mut b = CHAT.to_vec();
            b.insert(3, ("one", x, 300.0));
            let mut n = sheet(&b, true, None);
            let mut px = n.look.to_vec();
            (37..40).for_each(|r| px[r * 50 + dark..r * 50 + dark + 10].fill(20));
            n.look = Arc::new(px);
            assert_eq!(old.is_still(&n, &Ours { typed: Some("one"), ..Ours::default() }).is_ok(), ok, "{x}");
        }
    }

    #[test]
    fn letters_that_went_into_another_field() {
        let form = |v: &[At]| page(&[&[("First", 20.0, 200.0), ("Second", 20.0, 300.0)], v].concat());
        let one = form(&[("one", 20.0, 230.0)]);
        let of = |typed| Ours { typed: Some(typed), ..Ours::default() };
        let at = form(&[]).is_still(&one, &of("one")).unwrap().at;
        assert_eq!(at.map(|r| r.y), Some(230.0));
        let next = Ours { at, ..of("two") };
        assert!(one.is_still(&form(&[("one", 20.0, 230.0), ("two", 20.0, 255.0)]), &next).is_ok());
        assert_eq!(one.is_still(&form(&[("one", 20.0, 230.0), ("two", 20.0, 330.0)]), &next), Err("another field"));
        assert_eq!(one.is_still(&one, &next), Err("the letters aren't seen"));
        // behind words that stood there, and in the place of a prompt
        assert!(form(&[]).is_still(&page(&[("Firstone", 20.0, 200.0), ("Second", 20.0, 300.0)]), &of("one")).is_ok());
        assert!(form(&[("Message", 20.0, 230.0)]).is_still(&one, &of("one")).is_ok());
    }
}
