//! Reading a long page, and going to its top or end, as plans: each takes a screen at rest and says what to do next.
//! Only the wheel is used, so nothing on the page is pressed.

use std::time::Duration;

use vision::{Rect, TextLine, TextQuery};

use crate::join::{Joined, Joiner, Text};

/// A turn of the wheel that tells the end of a page from a wheel that does nothing, in points. More than
/// AssistiveTouch's button and a line of text are high, so what the button hides at the very end shows once beside it.
const CHECK: f32 = 84.0;
/// So many turns in a row that move nothing, and the mice are gone or there is nothing to scroll.
const DEAD: u32 = 3;
/// How far past the end a page may come to rest, in points.
const SLACK: f32 = 6.0;
/// More gaps than this, and the text is of no use.
const GAPS: u32 = 3;
/// So many screens that don't follow on, without a new row between them, make a gap.
const TRIES: u32 = 7;
/// What a page gets to load more, once it seems to be over.
const LOAD: Duration = Duration::from_millis(1000);
/// And this many times that while something at its end keeps moving.
const LOADS: u32 = 8;

/// A screen at rest.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub lines: &'a [TextLine],
    /// Nothing but the pointer and small things changed since the view before.
    pub same: bool,
    /// How far the drawing moved since the view before, in pixels, positive further down. Only needed with little text.
    pub drawn: Option<f32>,
    /// Something small keeps moving, such as a spinner.
    pub busy: bool,
    /// What hides a part of the page: our pointer, and AssistiveTouch's button.
    pub hidden: &'a [Rect],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// The wheel, in points. Positive reveals what is further down.
    Roll(f32),
    Rest(Duration),
    /// Neither way moves anything: make sure that iOS takes the wheel, then show the page again.
    CheckWheel,
    Done(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Tried twice, with room behind it.
    End,
    /// The end, but something there keeps moving.
    Loading,
    /// It scrolls neither way: all of it is on one screen.
    Fits,
    Found,
    /// The most screens or letters, and more below.
    Limit,
    /// Too little follows on from one screen to the next.
    Torn,
}

/// Is this the end? A step back has to find room and the same step forward none, twice.
#[derive(Clone, Copy, Debug, Default)]
struct Edge {
    back: f32,
    proofs: u32,
    dead: u32,
    waits: u32,
    checked: bool,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    Back,
    /// The way back found no room: it may be the page's start.
    Try,
    Forth,
    Resting,
    Wheel,
}

enum Told {
    Do(Act),
    /// There is more of the page.
    More,
}

impl Edge {
    fn on(&self) -> bool {
        self.stage != Stage::Idle
    }

    fn start(&mut self) -> Act {
        self.stage = Stage::Back;
        // rows that look alike and stand as far apart as the step would seem to stay
        Act::Roll(-(CHECK - 13.0 * (self.dead + self.proofs) as f32))
    }

    /// `went`: points along the way since the last act. None: it can't be told.
    fn next(&mut self, went: Option<f32>, busy: bool) -> Told {
        let Some(went) = went else {
            *self = Edge::default();
            return Told::More;
        };
        match self.stage {
            Stage::Idle => Told::Do(self.start()),
            Stage::Back if went > -1.0 => {
                self.stage = Stage::Try;
                Told::Do(Act::Roll(CHECK - 13.0 * self.dead as f32))
            }
            Stage::Try if went >= 1.0 => {
                *self = Edge { checked: self.checked, ..Edge::default() };
                Told::More
            }
            Stage::Try => {
                self.dead += 1;
                if self.dead < DEAD {
                    return Told::Do(self.start());
                }
                if self.checked {
                    return Told::Do(Act::Done(End::Fits));
                }
                (self.stage, self.checked) = (Stage::Wheel, true);
                Told::Do(Act::CheckWheel)
            }
            Stage::Wheel => {
                self.dead = 0;
                Told::Do(self.start())
            }
            Stage::Back => {
                (self.stage, self.back) = (Stage::Forth, -went);
                Told::Do(Act::Roll(self.back + CHECK))
            }
            Stage::Forth => {
                let short = self.back - went;
                if short < -SLACK {
                    *self = Edge::default();
                    return Told::More;
                }
                if short > SLACK {
                    // that turn got lost, or a part of it
                    self.dead += 1;
                    self.back = short;
                    if self.dead > 2 * DEAD {
                        *self = Edge::default();
                        return Told::More;
                    }
                    return Told::Do(Act::Roll(short + CHECK));
                }
                self.dead = 0;
                self.proofs += 1;
                if self.proofs >= 2 && !busy {
                    return Told::Do(Act::Done(End::End));
                }
                if self.waits >= LOADS {
                    return Told::Do(Act::Done(End::Loading));
                }
                self.waits += 1;
                self.stage = Stage::Resting;
                Told::Do(Act::Rest(LOAD))
            }
            Stage::Resting => Told::Do(self.start()),
        }
    }
}

/// `read` with `text`: what stands in the row of this label, on both sides, and right under it, as with large text.
/// Empty: the label is there and nothing beside it was read. That is not the same as no value: a lone 0 is not read.
pub fn row<'a>(lines: &'a [TextLine], label: &Rect) -> Vec<&'a TextLine> {
    let over = |l: &TextLine| label.intersect(&l.bounds).area() > 0.3 * l.bounds.area();
    let mut out: Vec<&TextLine> = lines.iter().filter(|l| !over(l) && (l.bounds.center().1 - label.center().1).abs() < 0.5 * label.h.max(l.bounds.h)).collect();
    let mut end = label.bottom();
    let mut below: Vec<&TextLine> = lines.iter().filter(|l| l.bounds.center().1 > label.bottom()).collect();
    below.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    for l in below {
        // the next row keeps more of a distance
        if l.bounds.y - end > 0.5 * label.h {
            break;
        }
        end = end.max(l.bounds.bottom());
        out.push(l);
    }
    out
}

pub struct Limits {
    pub screens: u32,
    pub letters: usize,
    /// Stop once this can be read.
    pub until: Option<String>,
}


impl Default for Limits {
    fn default() -> Limits {
        Limits { screens: 10, letters: 12_000, until: None }
    }
}

/// `read`: all text from here on, down or up.
pub struct Read {
    pub(crate) join: Joiner,
    up: bool,
    pt: f32,
    limits: Limits,
    /// What the last turn was asked for, in points along the way.
    asked: f32,
    /// And since the last screen that was taken in.
    since: f32,
    far: f32,
    /// The furthest the page stood, in pixels.
    most: f32,
    /// Steps back since the last new row, and how far was read then.
    tries: u32,
    known: f32,
    gaps: u32,
    edge: Edge,
    /// The screen that may be the last, and where it stood.
    last: (Vec<TextLine>, f32),
    begun: bool,
    end: Option<End>,
}

impl Read {
    /// `size` in pixels, `pt` pixels per point.
    pub fn new(up: bool, size: (f32, f32), pt: f32, limits: Limits) -> Read {
        Read { join: Joiner::new(up, size, pt), up, pt, limits, asked: 0.0, since: 0.0, far: 0.0, most: 0.0, tries: 0, known: 0.0, gaps: 0, edge: Edge::default(), last: (Vec::new(), 0.0), begun: false, end: None }
    }

    fn roll(&mut self, points: f32) -> Act {
        self.asked = points;
        self.since += points;
        Act::Roll(if self.up { -points } else { points })
    }

    fn done(&mut self, e: End) -> Act {
        self.end = Some(e);
        Act::Done(e)
    }

    fn found(&self) -> bool {
        let q = |t: &str| TextQuery { matching: proto::TextMatch::Contains, ..TextQuery::from(t) };
        // its words, not a close spelling
        self.limits.until.as_deref().is_some_and(|t| vision::find_all(self.join.added(), &q(t)).iter().any(|m| m.score > 0.9))
    }

    pub fn next(&mut self, v: View) -> Act {
        self.join.hide(v.hidden);
        if !self.begun {
            self.begun = true;
            self.join.start(v.lines);
            if self.found() {
                return self.done(End::Found);
            }
            if self.limits.screens <= 1 {
                return self.done(End::Limit);
            }
            let step = self.join.step() / self.pt;
            return self.roll(step);
        }
        let way = if self.up { -1.0 } else { 1.0 };
        let before = self.join.off();
        let drawn = if v.same { Some(0.0) } else { v.drawn.map(|d| d * way) };
        // equal rows would explain many distances, but the same screen as before the check is the same place
        let joined = if self.edge.stage == Stage::Forth && self.join.stands_at(v.lines, &self.last.0, self.last.1) {
            Joined::Moved(self.last.1 - before)
        } else {
            self.join.add(v.lines, drawn, self.since * self.pt)
        };
        let went = match joined {
            Joined::Still => Some(0.0),
            Joined::Lost => None,
            _ => Some((self.join.off() - before) / self.pt),
        };
        // it went back when it was turned on: something above came, went or grew
        if went.is_some_and(|w| w * self.asked < 0.0 && w.abs() > SLACK) && self.since == self.asked {
            self.join.unsteady();
        }
        if went.is_some() {
            self.since = 0.0;
        }
        if self.found() {
            return self.done(End::Found);
        }
        if self.edge.on() {
            if let Told::Do(act) = self.edge.next(went, v.busy) {
                return match act {
                    Act::Roll(p) => self.roll(p),
                    Act::Done(e) => self.done(e),
                    a => a,
                };
            }
        } else if went == Some(0.0) || went.is_some_and(|w| w.abs() < 1.0) {
            self.last = (v.lines.to_vec(), self.join.off());
            let Told::Do(act) = self.edge.next(went, v.busy) else { return self.done(End::Torn) };
            let Act::Roll(p) = act else { return act };
            return self.roll(p);
        }
        if went.is_none() {
            self.tries += 1;
            // in the end to somewhere new: what can't be joined there begins a part of its own
            if self.tries % 4 != 0 && self.tries < TRIES {
                // back to where something is known again
                let step = -0.45 * self.join.step() / self.pt;
                return self.roll(step);
            }
            if self.tries < TRIES {
                let step = self.join.step() / self.pt;
                return self.roll(step);
            }
            if self.gaps == GAPS {
                return self.done(End::Torn);
            }
            self.gaps += 1;
            self.join.gap(v.lines);
            (self.since, self.most, self.tries) = (0.0, 0.0, 0);
        } else if self.join.read() > self.known + 1.0 {
            self.tries = 0;
        }
        self.known = self.join.read();
        let off = self.join.off();
        self.far += (off - self.most).max(0.0) / self.join.height().max(1.0);
        self.most = self.most.max(off);
        if self.far + 1.0 >= self.limits.screens as f32 || self.join.letters() >= self.limits.letters {
            return self.done(End::Limit);
        }
        // small steps where rows came or went, to see what is known on both sides of them
        let step = self.join.step() / self.pt * if self.tries > 0 { 0.4 } else { 1.0 };
        self.roll(step)
    }

    /// It scrolls neither way, by what is known of the wheel.
    pub fn fits(&mut self) {
        self.end = Some(End::Fits);
    }

    /// Where the page stands, which part of it this is after so many gaps, and the room between the bars. All along the
    /// way of reading, in pixels.
    pub fn place(&self) -> (f32, u32, (f32, f32)) {
        (self.join.off(), self.gaps, self.join.zone())
    }

    /// The time is over: what was read so far counts.
    pub fn stop(&mut self) {
        self.end = Some(End::Limit);
    }

    pub fn finish(self) -> (Text, Option<End>) {
        let end = matches!(self.end, Some(End::End | End::Loading | End::Fits));
        (self.join.finish(end), self.end)
    }
}

/// `scroll` with `to`: quickly there, and then the same proof.
pub struct Far {
    up: bool,
    /// The screen's height in points.
    height: f32,
    left: u32,
    begun: bool,
    edge: Edge,
}

impl Far {
    pub fn new(up: bool, height: f32, turns: u32) -> Far {
        Far { up, height, left: turns, begun: false, edge: Edge::default() }
    }

    /// `went`: points the page moved since the last act, positive further down. None: not to be told, but it moved.
    pub fn next(&mut self, went: Option<f32>, busy: bool) -> Act {
        let way = if self.up { -1.0 } else { 1.0 };
        let turn = |a: Act| if let Act::Roll(p) = a { Act::Roll(p * way) } else { a };
        let went = went.map(|w| w * way);
        if self.edge.on() || self.begun && went.is_some_and(|w| w.abs() < 1.0) {
            if let Told::Do(a) = self.edge.next(went, busy) {
                return turn(a);
            }
        }
        self.begun = true;
        if self.left == 0 {
            return Act::Done(End::Limit);
        }
        self.left -= 1;
        turn(Act::Roll(0.9 * self.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Page, Rng};

    /// Runs a plan on a page. `late`: rows that load, each after so many rests at the end.
    fn run(p: &mut Page, up: bool, limits: Limits, mut late: Vec<(u32, usize)>) -> (Text, End, u32) {
        let mut plan = Read::new(up, p.size(), p.pt, limits);
        let (mut turns, mut rests, mut before) = (0, 0, p.off);
        loop {
            let mut lines = p.see();
            // their numbers are for the joiner's tests
            lines.iter_mut().for_each(|l| l.words.clear());
            let act = plan.next(View { lines: &lines, same: p.off == before && p.banner == 0.0 && p.slips == 0.0, drawn: None, busy: !late.is_empty(), hidden: &[] });
            before = p.off;
            match act {
                Act::Roll(d) => {
                    turns += 1;
                    assert!(turns < 400, "no end: {} of {}, gaps {}, {:?}", p.off, p.last(), plan.gaps, plan.edge);
                    p.roll(d * p.pt);
                }
                Act::Rest(_) => {
                    rests += 1;
                    if late.first().is_some_and(|l| rests >= l.0) {
                        let n = late.remove(0).1;
                        rests = 0;
                        p.more(n);
                    }
                }
                Act::CheckWheel => {}
                Act::Done(e) => return (plan.finish().0, e, turns),
            }
        }
    }

    const ALL: fn() -> Limits = || Limits { screens: 1000, letters: usize::MAX, until: None };

    #[test]
    fn reads_to_a_proven_end() {
        for seed in 1..400u64 {
            let mut r = Rng(seed * 7919);
            let mut p = Page::any(&mut r);
            (p.slips, p.scatter, p.dead) = (0.02, 0.2, 0.05);
            let up = r.chance(0.3);
            if up {
                p.off = p.last();
            }
            let fits = p.last() < 2.0 * p.pt;
            let (t, e, _) = run(&mut p, up, ALL(), Vec::new());
            assert!(e == End::End || fits && e == End::Fits, "{seed}: {e:?} {}", p.last());
            assert_eq!(p.off, if up { 0.0 } else { p.last() }, "{seed}");
            let last = p.rows[if up { 0 } else { p.rows.len() - 1 }].text.clone();
            assert!(p.slips > 0.0 && (t.text.contains(&last) || t.text.lines().any(|l| vision::similarity(l.split("  ").next().unwrap(), &last) > 0.6)), "{seed}: {last} not in {}", t.text);
        }
    }

    #[test]
    fn rows_that_load_late_are_waited_for() {
        for seed in 1..200u64 {
            let mut r = Rng(seed * 104_729);
            let mut p = Page::any(&mut r);
            let n = p.rows.len();
            let (t, e, _) = run(&mut p, false, ALL(), vec![(1, 20), (3, 20), (5, 20)]);
            assert_eq!((e, p.rows.len(), t.gaps), (End::End, n + 60, 0), "{seed}");
            assert!(t.text.contains("Late 59"), "{seed}");
        }
    }

    #[test]
    fn a_page_that_never_ends_stops_at_the_limit() {
        let mut p = Page::any(&mut Rng(5));
        p.more(2000);
        let (_, e, turns) = run(&mut p, false, Limits { screens: 10, ..ALL() }, Vec::new());
        assert_eq!(e, End::Limit);
        assert!((12..30).contains(&turns), "{turns}");
        p.off = 0.0;
        let (t, e, _) = run(&mut p, false, Limits { letters: 500, ..ALL() }, Vec::new());
        assert!(e == End::Limit && t.text.len() < 3000);
        p.off = 0.0;
        let (t, e, _) = run(&mut p, false, Limits { until: Some("Late 40".into()), ..ALL() }, Vec::new());
        assert!(e == End::Found && t.text.contains("Late 40") && !t.text.contains("Late 90"), "{e:?} {}", t.text);
    }

    #[test]
    fn a_page_that_does_not_scroll_is_read_once_and_the_wheel_is_checked() {
        let mut p = Page::any(&mut Rng(9));
        p.rows.truncate(4);
        let (t, e, turns) = run(&mut p, false, ALL(), Vec::new());
        assert_eq!((e, t.gaps), (End::Fits, 0));
        assert!(turns <= 14 && p.rows.iter().all(|r| t.text.contains(&r.text)), "{turns} {}", t.text);
    }

    #[test]
    fn a_row_gives_its_value_wherever_it_stands() {
        let at = |t: &str, x: f32, y: f32| TextLine { text: t.into(), bounds: Rect::new(x, y, 10.0 * t.len() as f32, 34.0), confidence: 1.0, words: Vec::new() };
        let v = [at("Name", 40.0, 100.0), at("Test Phone", 600.0, 102.0), at("Songs", 40.0, 188.0), at("Version", 40.0, 276.0), at("26.4.2", 40.0, 318.0), at("Model", 40.0, 408.0), at("3", 10.0, 410.0)];
        let told = |i: usize| row(&v, &v[i].bounds).iter().map(|l| l.text.as_str()).collect::<Vec<_>>();
        assert_eq!(told(0), ["Test Phone"]);
        // a zero that the reader left out: nothing, and no guess
        assert!(told(2).is_empty());
        assert_eq!(told(3), ["26.4.2"]);
        assert_eq!(told(5), ["3"]);
    }

    #[test]
    fn far_ends_only_at_the_end() {
        for seed in 1..500u64 {
            let mut r = Rng(seed * 31_337);
            let mut p = Page::any(&mut r);
            (p.scatter, p.dead, p.double) = (0.2, 0.1, 0.05);
            let up = r.chance(0.5);
            p.off = (p.last() * r.unit()).round();
            let mut plan = Far::new(up, p.h / p.pt, 60);
            let mut before = p.off;
            for i in 0.. {
                assert!(i < 200, "{seed}");
                // a long way can't be measured
                let went = Some((p.off - before) / p.pt).filter(|w| w.abs() < 0.6 * p.h / p.pt);
                before = p.off;
                match plan.next(went, false) {
                    Act::Roll(d) => p.roll(d * p.pt),
                    Act::Done(e) => {
                        assert!(e == End::End || e == End::Fits && p.last() < 2.0, "{seed}: {e:?}");
                        assert_eq!(p.off, if up { 0.0 } else { p.last() }, "{seed}");
                        break;
                    }
                    _ => {}
                }
            }
        }
        let mut endless = Far::new(false, 800.0, 30);
        let mut turns = 0;
        while let Act::Roll(_) = endless.next(None, false) {
            turns += 1;
        }
        assert_eq!(turns, 30);
    }
}
