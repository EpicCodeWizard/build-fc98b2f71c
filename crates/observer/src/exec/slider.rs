//! `set_slider`: the knob to a share of its track. The finger stays down until the picture shows it there, so that no
//! value beyond the goal is ever set on the way.

use super::*;
use phone::{Axis, Grip, Hold};
use vision::Slider;

/// Near enough, in points.
const NEAR: f32 = 1.5;
/// A share that may be further off than this, in hundredths, says nothing about whether the wanted one was reached.
const MOST: f32 = 1.5;
/// Where a knob that isn't iOS's own would be for the same share may differ by this much, in hundredths, and not more.
const APART: f32 = 1.0;
const LOOKS: u32 = 16;
/// A knob that doesn't follow so far, in points, doesn't at all.
const DEAD: f64 = 30.0;
/// The finger goes so far across the track before each look, in points: the pointer would lie over the knob. A slider keeps its
/// value there. Measured for 40 and 150.
const ASIDE: f64 = 44.0;
/// What lies this close to the track is in the way, in points.
const CLEAR: f32 = 14.0;
/// Past an end, so that it's the very end. At least that, and for a wide knob so far that one goes there too whose middle goes to the end.
const PAST: f64 = 20.0;
const OVER: f64 = 8.0;
/// The hands lift a finger by themselves after 10 s, wherever it is. Before that it has to be on its way back.
const HELD: Duration = Duration::from_secs(7);
/// Two looks before the press, to tell a knob that moves by itself.
const ALONE: Duration = Duration::from_millis(300);

/// Where the knob's middle can be, in native pixels.
#[derive(Clone, Copy, Debug)]
struct Rail {
    /// Of the lowest share.
    from: (f32, f32),
    long: f32,
    /// Of the knob.
    half: f32,
    upright: bool,
    pt: f32,
}

impl Rail {
    fn of(s: &Slider, pt: f32) -> Rail {
        let (t, c) = (&s.track, s.track.center());
        if s.upright {
            let half = s.knob.map_or(0.0, |k| k.h / 2.0);
            Rail { from: (c.0, t.bottom() - half), long: t.h - 2.0 * half, half, upright: true, pt }
        } else {
            let half = s.knob.map_or(0.0, |k| k.w / 2.0);
            Rail { from: (t.x + half, c.1), long: t.w - 2.0 * half, half, upright: false, pt }
        }
    }

    fn at(&self, share: f32) -> (f32, f32) {
        let d = share * self.long;
        if self.upright { (self.from.0, self.from.1 - d) } else { (self.from.0 + d, self.from.1) }
    }

    /// Points of the picture from one share to another, right and down positive.
    fn way(&self, a: f32, b: f32) -> f64 {
        ((b - a) * self.long / self.pt) as f64 * if self.upright { -1.0 } else { 1.0 }
    }

    /// How far a place is from the line of the track, in points.
    fn beside(&self, p: (f32, f32)) -> f32 {
        (if self.upright { p.0 - self.from.0 } else { p.1 - self.from.1 }).abs() / self.pt
    }

    fn off(&self, a: f32, b: f32) -> f32 {
        ((a - b) * self.long / self.pt).abs()
    }

    /// How much of a share any edge that is read may be off.
    fn edge(&self) -> f32 {
        Slider::EDGE * self.pt / self.long.max(1.0)
    }

    /// How far off its share may be because nobody knows whether the knob hangs over the ends, in points.
    fn open(&self, s: &Slider) -> f32 {
        ((s.within - self.edge()) * self.long / self.pt).max(0.0)
    }

    /// How far apart two places are along the track, in points.
    fn along(&self, a: (f32, f32), b: (f32, f32)) -> f32 {
        (if self.upright { a.1 - b.1 } else { a.0 - b.0 }).abs() / self.pt
    }

    /// How far apart the shares are that a knob at the place of `share` can mean.
    fn apart(&self, share: f32) -> f32 {
        self.half / (self.long + 2.0 * self.half).max(1.0) * (1.0 - 2.0 * share).abs()
    }

    fn past(&self) -> f64 {
        PAST.max((self.half / self.pt) as f64 + OVER)
    }
}

/// Where the knob was last seen under the finger, and why the finger went no further.
#[derive(Clone, Copy, Debug)]
struct Held {
    at: Option<f32>,
    stop: Stop,
    /// It went well past an end, the highest one if true, and the knob went as far as it could.
    pushed: Option<bool>,
    /// The knob's middle then.
    knob: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stop {
    /// At the goal, or as near as the picture tells.
    There,
    /// The finger went on, and the knob stayed: a slider with steps.
    Stood,
    /// The screen ended.
    Room,
    /// It never came to rest.
    Looks,
}

/// The number in a text, and the text around it.
fn amount(s: &str) -> Option<(f64, String)> {
    let digits = |c: char| c.is_ascii_digit();
    let a = s.find(digits)?;
    let mut b = a + s[a..].find(|c: char| !digits(c) && c != '.' && c != ',').unwrap_or(s.len() - a);
    b = a + s[a..b].trim_end_matches(['.', ',']).len();
    let v = s[a..b].replace(',', ".").parse::<f64>().ok()?;
    let minus = s[..a].ends_with(['-', '\u{2212}']);
    let around = s[..a].trim_end_matches(['-', '\u{2212}']).trim().to_owned() + "#" + s[b..].trim();
    Some((if minus { -v } else { v }, around.to_lowercase()))
}

/// The share where a wanted number should show, from those seen so far.
fn aim(seen: &[(f32, f64)], want: f64) -> Option<f32> {
    let above = seen.iter().filter(|s| s.1 > want).min_by(|a, b| a.1.total_cmp(&b.1));
    let below = seen.iter().filter(|s| s.1 < want).max_by(|a, b| a.1.total_cmp(&b.1));
    let (a, b) = match (below, above) {
        (Some(a), Some(b)) => (a, b),
        // both on one side: on along the line through the two nearest
        _ => {
            let mut v: Vec<_> = seen.iter().collect();
            v.sort_by(|a, b| (a.1 - want).abs().total_cmp(&(b.1 - want).abs()));
            v.dedup_by(|a, b| a.1 == b.1);
            (*v.first()?, *v.get(1)?)
        }
    };
    Some((a.0 as f64 + (want - a.1) * (b.0 - a.0) as f64 / (b.1 - a.1)).clamp(0.0, 1.0) as f32)
}

/// Moves along the track, and then off it if the finger is still there.
fn beside<R>(h: &mut dyn Hold, upright: bool, more: bool, go: impl FnOnce(&mut dyn Hold) -> Result<R>) -> Result<R> {
    let r = go(h)?;
    let (x, y) = h.finger();
    let off = if more { ASIDE } else { -ASIDE };
    match upright {
        true if x == 0.0 => h.by(off, 0.0)?,
        false if y == 0.0 => h.by(0.0, off)?,
        _ => {}
    }
    Ok(r)
}

impl Exec<'_> {
    pub(super) fn set_slider(&mut self, target: &Target, share: f32, a: &Action) -> Result<()> {
        if !(0.0..=100.0).contains(&share) {
            return Err(Error::new(Code::BadRequest, "`share` is 0 to 100"));
        }
        self.fine_enough()?;
        let goal = a.until.as_ref();
        let s = self.locate(target, a.timeout_ms.map_or(Duration::from_secs(3), Duration::from_millis), false)?;
        self.bare_place(s)?;
        let was = self.bare_slider(s)?;
        let rail = Rail::of(&was, vision::point_scale(s.size.0, s.size.1));
        let want = share / 100.0;
        let there = goal.map_or(Ok(rail.off(was.share, want) <= NEAR), |g| self.wanted(g))?;
        // one that goes over the ends may stand short of its own, and the way there takes it along
        let short = goal.is_none() && (want <= 0.0 || want >= 1.0) && was.drawn.is_some_and(|(a, b)| (b - a) * 100.0 > APART);
        if there && !short && (goal.is_some() || was.within * 100.0 <= MOST) {
            self.notes.push(format!("Nothing to do: the knob is at {}", told(&was)));
            return Ok(());
        }
        // an end is found by going there
        if there && want > 0.0 && want < 1.0 {
            return Err(nothing(format!("The knob is at {}, and the picture doesn't tell where exactly this slider ends, so whether that is {share:.0} can't be told. For an exact value: `until` with the wanted text, if the page shows the value as text", told(&was))));
        }
        // the ends themselves can be told by going past them
        if goal.is_none() && was.knob.is_some() && want > 0.0 && want < 1.0 {
            let apart = if was.drawn.is_none() { rail.apart(want) } else { 0.0 };
            if apart * 100.0 > APART || (apart / 2.0 + rail.edge()) * 100.0 > MOST {
                let why = if apart * 100.0 > APART { "this isn't iOS's own knob, and whether it goes over the ends of its track the picture doesn't tell" } else { "this slider is too short to be read so exactly" };
                return Err(nothing(format!("Whether the knob would be at {share:.0} couldn't be told afterwards: {why}. The knob is at {}. 0 and 100 can be set. For another value: `until` with the wanted text, if the page shows the value as text. Otherwise the user has to set it by hand", told(&was))));
            }
        }
        let room = vision::slider_room(&self.now()?.planes(), &was, want);
        if !room {
            return Err(nothing("Something lies over the place where the knob would go, so it couldn't be told afterwards whether it arrived. Move that away first, or use `drag`".into()));
        }
        // the finger goes beside the track, on either side, and can't be helped any more once it is down
        let side = ASIDE as f32 * rail.pt;
        let ends: Vec<Point> = [0.0, 1.0]
            .into_iter()
            .flat_map(|e| [-side, side].map(|d| (rail.at(e), d)))
            .map(|(p, d)| if rail.upright { (p.0 + d, p.1) } else { (p.0, p.1 + d) })
            .map(|p| Spot { p: (p.0.clamp(0.0, s.size.0 as f32 - 1.0), p.1.clamp(0.0, s.size.1 as f32 - 1.0)), size: s.size }.point())
            .collect();
        let before = self.reconnected;
        self.reach(&ends, s.size)?;
        if self.reconnected != before {
            // the pointer was moved about until it showed, and may lie on the knob
            self.park_aside(s)?;
        }
        self.wait(ALONE)?;
        let f = self.now()?;
        let now = self.slider_at(&f, s.p).map_err(|why| nothing(self.which(&f, why)))?;
        if rail.off(was.share, now.share) > 1.0 {
            return Err(nothing("This knob moves by itself, as the position of a song or video does, so it can't be set to a share for certain. Use `drag`".into()));
        }
        // the middle of the knob, whatever its share may be
        let from = Spot { p: now.knob.map_or_else(|| rail.at(now.share), |k| k.center()), size: s.size };
        self.basis = Some(Basis::Seen(f.clone()));
        let home = self.home_again();
        self.arrive_at(from)?;
        self.may_open = home;
        let mut h = self.take_hold(from, Grip::slider(if rail.upright { Axis::Down } else { Axis::Across }))?;
        self.may_open = false;
        let held = self.guide(&mut h, &rail, &now, want, goal)?;
        let up = Instant::now();
        let r = h.lift();
        self.clock.input += up.elapsed();
        r.map_err(|e| self.blame(e))?;
        self.look_after(&rail, from, held, &now, want, goal)
    }

    /// The slider there, once AssistiveTouch's button is out of its way: beside a track it hides from the reader where that ends.
    fn bare_slider(&mut self, s: Spot) -> Result<Slider> {
        let pt = vision::point_scale(s.size.0, s.size.1);
        let mut f = self.now()?;
        let mut r = self.slider_at(&f, s.p);
        let mut cleared = false;
        for moved in [false, true] {
            // where the track isn't known, both ways it can go through that place
            let near = match &r {
                Ok(v) => vec![v.track.union(&v.knob.unwrap_or(v.track)).grow(CLEAR * pt)],
                Err(_) => {
                    let (w, h, d) = (s.size.0 as f32, s.size.1 as f32, CLEAR * pt);
                    vec![Rect::new(0.0, s.p.1 - d, w, 2.0 * d), Rect::new(s.p.0 - d, 0.0, 2.0 * d, h)]
                }
            };
            let Some((b, _)) = self.find_button(&f)?.filter(|(b, _)| near.iter().any(|n| !n.intersect(b).is_empty())) else { break };
            if moved {
                // only what is in the way of a track that is known counts
                if r.is_ok() {
                    r = Err("AssistiveTouch's floating button lies over it and can't be moved away".into());
                }
                break;
            }
            cleared = self.clear_button(Spot { p: b.center(), size: s.size })?;
            if !cleared {
                break;
            }
            self.park_aside(s)?;
            f = self.now()?;
            r = self.slider_at(&f, s.p);
        }
        r.map_err(|why| {
            let why = self.which(&f, why);
            let why = format!("No slider that can be told for certain here ({why}). Give `at` on its knob, or use `drag`");
            if cleared { refused(format!("{why}. AssistiveTouch's floating button was moved aside, nothing else was touched")) } else { nothing(why) }
        })
    }

    pub(super) fn slider_at(&mut self, f: &Frame, p: (f32, f32)) -> std::result::Result<Slider, vision::Unclear> {
        let t = Instant::now();
        let r = vision::slider(&f.planes(), p);
        self.clock.vision += t.elapsed();
        r
    }

    /// To the goal with the finger down. Gives the share it was last seen at. On an error the finger goes back to the start.
    fn guide(&mut self, h: &mut Box<dyn Hold>, rail: &Rail, first: &Slider, want: f32, goal: Option<&Condition>) -> Result<Held> {
        let was = first.share;
        let number = goal.and_then(|g| g.text.as_deref()).and_then(amount);
        let (mut aimed, mut at, mut seen) = (want, None::<f32>, Vec::<(f32, f64)>::new());
        let (mut follows, mut dead) = (false, None::<f64>);
        let mut same = 0;
        let down = Instant::now();
        // to the side that has more room
        let middle = if rail.upright { rail.from.0 < self.rotated_for.0 as f32 * 0.5 } else { rail.from.1 < self.rotated_for.1 as f32 * 0.5 };
        for _ in 0..LOOKS {
            if goal.is_some() && down.elapsed() > HELD {
                break;
            }
            let end = if aimed <= 0.0 { rail.way(PAST_SHARE, 0.0).signum() } else if aimed >= 1.0 { rail.way(0.0, PAST_SHARE).signum() } else { 0.0 };
            let mut to = rail.way(was, aimed) + end * rail.past();
            // no further than the screen goes, seen from where the finger is
            let (less, more) = h.room();
            let finger = if rail.upright { h.finger().1 } else { h.finger().0 };
            let far = to;
            to = to.clamp(finger - less + 1.0, finger + more - 1.0);
            let place = |share: f32| rail.at(share);
            self.path.go(place(aimed));
            // once it follows, from where it is seen now: what it was at the start may have been read a little wrong
            let on = if let Some(d) = dead { Some(d - finger) } else if end != 0.0 { Some(to - finger) } else { at.filter(|_| follows).map(|a| rail.way(a, aimed)) };
            let (f, all) = self.guided(h, |h| {
                beside(h, rail.upright, middle, |h| {
                    let Some(d) = on else { return h.approach(to) };
                    let d = d.clamp(1.0 - less, more - 1.0);
                    if rail.upright { h.by(0.0, d)? } else { h.by(d, 0.0)? }
                    Ok(true)
                })
            })?;
            let now = match self.slider_at(&f, place(at.unwrap_or(was))).or_else(|_| self.slider_at(&f, place(aimed))) {
                Ok(s) if s.upright == rail.upright && rail.beside(s.track.center()) < 20.0 => Some((s.share_from(first, rail.pt), s.knob.map(|k| k.center()))),
                // the page went with the finger instead
                Ok(_) => return Err(unproven("Something else than the slider moved, and the finger went back. Look".into())),
                // some knobs grow or change under a finger
                Err(_) => None,
            };
            let Some((now, knob)) = now else {
                if goal.is_none() && !all {
                    // the scale can't be measured then: as a slider goes, and the look after the finger is up decides
                    self.guided(h, |h| h.content(to))?;
                }
                if let Some(g) = goal
                    && !self.wanted(g)?
                {
                    return Err(unproven("The knob can't be seen under the finger, and what `until` asks for did not come. The finger went back to where it was".into()));
                }
                return Ok(Held { at: None, stop: Stop::There, pushed: None, knob: None });
            };
            follows |= h.followed(rail.way(was, now));
            if !follows && rail.off(now, was) < 1.0 && rail.off(was, aimed) > NEAR {
                let gone = if rail.upright { h.finger().1 } else { h.finger().0 }.abs();
                if gone >= to.abs().max(DEAD) - 1.0 {
                    return Err(unproven(format!("The knob did not follow a finger that went {gone:.0} points, so nothing was set. It may be switched off, another kind of control, or go in larger steps than that")));
                }
                // first all of the way, then a little further each time: one that an app built itself can keep the first 10 points
                dead = Some(if gone < to.abs() - 1.0 { to } else { to.signum() * (gone + 4.0) });
                at = Some(now);
                continue;
            }
            dead = None;
            if follows {
                self.u.note_mouse(Mouse::Taken);
            }
            let gone = (if rail.upright { h.finger().1 } else { h.finger().0 } - finger).abs();
            let rests = at.is_some_and(|a| rail.off(a, now) < 0.5);
            // a finger that stays proves nothing about the knob
            same = if rests && gone >= 1.0 { same + 1 } else { 0 };
            at = Some(now);
            if let Some(g) = goal {
                if self.wanted(g)? {
                    return Ok(Held { at, stop: Stop::There, pushed: None, knob });
                }
                if let Some((n, around)) = &number {
                    let lines = self.lines(&f)?;
                    let mut shown: Vec<f64> = lines.iter().filter_map(|l| amount(&l.text)).filter(|(_, a)| a == around).map(|x| x.0).collect();
                    shown.dedup();
                    // more than one number of this form: which is the slider's?
                    if let [v] = shown[..] {
                        seen.push((now, v));
                    }
                    if let Some(next) = aim(&seen, *n) {
                        aimed = next;
                        continue;
                    }
                }
                if all && same > 0 {
                    break;
                }
                continue;
            }
            let near = rail.off(now, want) <= NEAR;
            let past = end != 0.0 && follows && (to - far).abs() < 1.0;
            // one with steps stays where it is, however the finger goes on
            if all && (near || same > 0 || rests) {
                let stop = if near || past { Stop::There } else if same > 0 { Stop::Stood } else { Stop::Room };
                return Ok(Held { at, stop, pushed: past.then_some(want >= 1.0), knob });
            }
        }
        if goal.is_some() {
            return Err(unproven("What `until` asks for did not come. The finger went back to where it was".into()));
        }
        Ok(Held { at, stop: Stop::Looks, pushed: None, knob: None })
    }

    /// With the finger up and the pointer out of the way: where the knob is now.
    fn look_after(&mut self, rail: &Rail, from: Spot, held: Held, first: &Slider, want: f32, goal: Option<&Condition>) -> Result<()> {
        self.park_aside(from)?;
        self.still_readable()?;
        let f = self.now()?;
        let Ok(seen) = self.slider_at(&f, rail.at(held.at.unwrap_or(want))).or_else(|_| self.slider_at(&f, from.p)) else {
            return Err(unproven("The slider was moved, and can't be seen any more. Look".into()));
        };
        let old = format!("It was at {}", told(first));
        // the page may have gone on when the finger was lifted
        // at the end its share looks the same a little before it, but its place doesn't
        // from close by its share is that of the end from the start, so only its place under the finger tells that it was there
        let ends = goal.is_none() && (want <= 0.0 || want >= 1.0);
        let back = ends && matches!(held.stop, Stop::There) && held.knob.zip(seen.knob).is_some_and(|(a, k)| rail.along(a, k.center()) > Slider::EDGE);
        let Some(now) = seen.since(first, rail.pt, held.pushed.filter(|_| !back)) else {
            return Err(unproven(format!("The slider was moved, and now another one stands there, or it lies elsewhere. Look. {old}")));
        };
        let is = told(&now);
        if let Some(g) = goal {
            if !self.wanted(g)? {
                return Err(unproven(format!("What `until` asks for was there while the finger was down, and is not any more. The knob is at {is}. {old}")));
            }
        } else if back {
            return Err(unproven(format!("The knob is at {is}. Its middle moved when the finger was lifted: it went back, or only changed its size. {old}")));
        } else if rail.off(now.share, want) > NEAR.max(rail.open(&now)) {
            // as both were read, before anything was known about the ends
            if held.at.is_none_or(|h| rail.off(h, seen.share) > NEAR * 2.0) {
                return Err(unproven(format!("The knob is at {is}, not at {:.0}: it moved when the finger was lifted. {old}", want * 100.0)));
            }
            // only one that goes as iOS's own does was led to the right place
            let own = first.knob.is_none() || first.drawn.is_some() && now.drawn.is_some();
            let why = match held.stop {
                Stop::Stood if own => {
                    self.notes.push(format!("The knob is at {is}, the nearest place it takes. {old}"));
                    return Ok(());
                }
                Stop::There if own && rail.off(now.share, want) <= NEAR * 2.0 => {
                    self.notes.push(format!("The knob is at {is}, as near as the finger got. {old}"));
                    return Ok(());
                }
                Stop::There | Stop::Stood if !own => "it hangs over the ends of its track, or may do so, which only showed on the way",
                Stop::There | Stop::Stood => "it went no further",
                Stop::Room => "the finger had no more room on the screen",
                Stop::Looks => "it didn't come to rest in time",
            };
            return Err(unproven(format!("The knob is at {is}, not at {:.0}: {why}. {old}", want * 100.0)));
        }
        if goal.is_none() && now.within * 100.0 > MOST {
            return Err(unproven(format!("The knob was moved and is at {is}: the picture doesn't tell where exactly this slider ends, so whether that is {:.0} can't be told. For an exact value: `until` with the wanted text, if the page shows the value as text. {old}", want * 100.0)));
        }
        let exact = if now.within * 100.0 > MOST { ". The picture doesn't tell where exactly this slider ends. For an exact value: `until` with the wanted text, if the page shows the value as text. Otherwise the user has to set it by hand" } else { "" };
        // an ending slider and one that takes no finger look the same there, so what was seen is said and no more
        let still = first.knob.zip(seen.knob).is_some_and(|(a, b)| rail.along(a.center(), b.center()) < 1.0);
        let how = if ends { ended(still, held.knob.is_some(), held.pushed.is_some()) } else { "" };
        self.notes.push(format!("The knob is at {is}.{how} {old}. What value that is, only the app tells{exact}"));
        Ok(())
    }
}

/// A knob that may hang over its track's ends stands at either of two shares, and the picture doesn't tell which. One that looks like
/// iOS's own is told as that one goes, with what it is if the app only draws it so.
fn told(s: &Slider) -> String {
    // 0.0100001 is 1
    let open = (s.within * 100.0 - 0.01).ceil();
    let is = s.share * 100.0;
    let mut t = if open > 1.0 { format!("{is:.0} of 100, give or take {open:.0}") } else { format!("{is:.0} of 100") };
    // one of 100 is what a share without more may be off by anyway
    if let Some((a, b)) = s.drawn.filter(|(a, b)| b - a + s.within > 0.0101) {
        let (a, b) = (((a - s.within) * 100.0).floor().max(0.0), ((b + s.within) * 100.0).ceil().min(100.0));
        t += &format!(" ({a:.0} to {b:.0} if the app draws this slider itself)");
    }
    t
}

/// Any part of the way: only its side counts.
const PAST_SHARE: f32 = 0.5;

/// What was seen of a knob that was to go to an end. `under`: it was seen under the finger, too.
fn ended(still: bool, under: bool, pushed: bool) -> &'static str {
    match (still, under, pushed) {
        (true, ..) => " The knob stands where it stood before: at its end already, or it takes no finger.",
        (_, false, _) => " It could not be seen under the finger, so it may have gone further and come back.",
        (_, _, true) => " The finger went past the end, and this is where the knob stands now that it has left.",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slider(track: Rect, upright: bool, knob: Option<Rect>, share: f32) -> Slider {
        Slider { track, upright, knob, share, within: 0.01, drawn: None, ticks: Vec::new(), sure: 0.9 }
    }

    #[test]
    fn a_place_is_told_with_what_is_open() {
        let at = |share, within, drawn| told(&Slider { within, drawn, ..slider(Rect::default(), false, None, share) });
        assert_eq!((at(0.81, 0.003, None), at(0.81, 0.01, None)), ("81 of 100".to_owned(), "81 of 100".to_owned()));
        assert_eq!(at(0.81, 0.0121, None), "81 of 100, give or take 2");
        assert_eq!(at(0.4, 0.005, Some((0.38, 0.4))), "40 of 100 (37 to 41 if the app draws this slider itself)");
        assert_eq!(at(0.0, 0.005, Some((0.0, 0.05))), "0 of 100 (0 to 6 if the app draws this slider itself)");
        assert_eq!(at(0.5, 0.005, Some((0.5, 0.503))), "50 of 100");
    }

    #[test]
    fn a_rail_is_as_long_as_the_way_of_the_knobs_middle() {
        let r = Rail::of(&slider(Rect::new(60.0, 1000.0, 884.0, 12.0), false, Some(Rect::new(60.0, 964.0, 84.0, 84.0)), 0.0), 3.0);
        assert_eq!((r.at(0.0), r.at(1.0)), ((102.0, 1006.0), (902.0, 1006.0)));
        assert!((r.way(0.25, 0.75) - 133.33).abs() < 0.01 && r.way(1.0, 0.0) < 0.0);
        // up is more, and up is less of y
        let r = Rail::of(&slider(Rect::new(100.0, 200.0, 12.0, 684.0), true, Some(Rect::new(64.0, 500.0, 84.0, 84.0)), 0.5), 3.0);
        assert_eq!((r.at(0.0), r.at(1.0)), ((106.0, 842.0), (106.0, 242.0)));
        assert!((r.way(0.0, 0.5) + 100.0).abs() < 0.01 && r.off(0.0, 0.5) == 100.0);
        // without a knob the fill goes from end to end
        assert_eq!(Rail::of(&slider(Rect::new(0.0, 0.0, 300.0, 10.0), false, None, 0.2), 3.0).long, 300.0);
    }

    #[test]
    fn of_a_knob_at_the_end_only_what_was_seen_is_told() {
        assert!(ended(true, true, false).contains("stood before") && ended(true, false, false).contains("stood before"));
        assert!(ended(false, false, false).contains("may have gone further"));
        assert!(ended(false, true, true).contains("stands now") && ended(false, true, false).is_empty());
    }

    #[test]
    fn numbers_and_what_stands_around_them() {
        assert_eq!(amount("Volume 45 %"), Some((45.0, "volume#%".into())));
        assert_eq!(amount("-3,5 dB"), Some((-3.5, "#db".into())));
        assert_eq!(amount("7."), Some((7.0, "#.".into())));
        assert_eq!(amount("loud"), None);
    }

    #[test]
    fn the_aim_gets_closer_with_each_look() {
        // the shown value goes with the square of the way
        let value = |s: f32| (s * s * 1000.0).round() as f64;
        for want in [10.0, 200.0, 777.0, 990.0] {
            let mut seen = vec![(0.4, value(0.4)), (0.6, value(0.6))];
            let mut looks = 0;
            while (seen.last().unwrap().1 - want).abs() > 2.0 {
                let s = aim(&seen, want).unwrap();
                seen.push((s, value(s)));
                looks += 1;
                assert!(looks < 9, "{want}: {seen:?}");
            }
        }
        assert_eq!(aim(&[(0.5, 3.0)], 4.0), None);
        assert_eq!(aim(&[(0.5, 3.0), (0.6, 3.0)], 4.0), None, "a value that doesn't change leads nowhere");
    }
}
