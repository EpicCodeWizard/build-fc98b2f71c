//! Finding what an action points at.

use super::*;
use crate::pick::Beside;

/// A finger's size in points: how much of the screen around a coordinate has to be unchanged.
pub(super) const FINGER: f32 = 22.0;

impl Exec<'_> {
    pub(super) fn map(&self, f: &Frame) -> Map {
        self.sight.last().map_or_else(|| self.u.default_map(f), |s| s.map)
    }

    /// Why a place doesn't tell which control is meant, with the places of both where it lies between two.
    pub(super) fn which(&self, f: &Frame, why: vision::Unclear) -> String {
        let vision::Unclear::Two(a, b) = why else { return why.to_string() };
        let map = self.map(f);
        let [a, b] = [a, b].map(|r| {
            let [x, y, w, h] = map.shown(r);
            format!("[{}, {}]", (x + w / 2.0).round(), (y + h / 2.0).round())
        });
        format!("two are as near to this place, at {a} and at {b}. Give a place on the one that is meant")
    }

    pub(super) fn query(&self, t: &Target, f: &Frame) -> TextQuery {
        TextQuery {
            text: t.text.clone().unwrap_or_default(),
            matching: t.matching.unwrap_or_default(),
            nth: t.nth,
            near: t.near.clone(),
            region: t.region.map(|r| self.map(f).native_rect(r)),
        }
    }

    /// A coordinate or an element: the agent already knows where. Refused when the place looks different now.
    pub(super) fn fixed(&mut self, t: &Target) -> Result<Option<Spot>> {
        if t.at.is_none() && t.element.is_none() {
            return Ok(None);
        }
        let f = self.now()?;
        let size = size_of(&f);
        let (p, shown, cited) = if let Some(at) = t.at {
            let shown = match t.frame_id {
                Some(id) => Some(self.sight.frame(id).cloned().ok_or_else(|| Error::new(Code::StaleFrame, format!("Frame {id} is too old to use")))?),
                None => self.sight.last().cloned(),
            };
            let p = shown.as_ref().map_or_else(|| self.u.default_map(&f), |s| s.map).native(at);
            (p, shown, t.frame_id.is_some())
        } else {
            let n = t.element.unwrap_or_default();
            let e = self.sight.elements.iter().find(|e| e.id == n);
            let e = e.ok_or_else(|| Error::new(Code::TargetNotFound, format!("There is no element {n} in the last `elements` view")).next("look with `screen` and `detail` `elements` for the numbers there are now."))?;
            (e.bounds.center(), self.sight.elements_of.clone(), true)
        };
        // later in the batch an uncited place is the agent's own guess about the new screen
        let shown = shown.filter(|_| cited || !self.touched);
        self.basis = shown.clone().map(|s| Basis::Given(Box::new(s)));
        if let Some(s) = shown.filter(|s| s.frame != f.id()) {
            let t = Instant::now();
            let changed = s.size != size || disturbed(s.thumb(), &*f, p, &self.path);
            self.clock.vision += t.elapsed();
            if changed {
                return Err(stale());
            }
        }
        if p.0 < 0.0 || p.1 < 0.0 || p.0 >= size.0 as f32 || p.1 >= size.1 as f32 {
            return Err(Error::new(Code::BadRequest, "That position is outside the last image"));
        }
        Ok(Some(Spot { p, size }))
    }

    pub(super) fn image_hits(&mut self, id: &str, f: &Frame, region: Option<Region>) -> Result<Vec<vision::Hit>> {
        let tpl = lock(&self.u.templates).get(id).map(|t| t.1.clone());
        let tpl = tpl.ok_or_else(|| Error::new(Code::BadRequest, format!("There is no template '{id}': make one with `screen` and `save_template`")))?;
        let area = region.map(|r| self.map(f).native_rect(r));
        let t = Instant::now();
        let mut v = tpl.find(&f.planes(), area, vision::Template::THRESHOLD);
        self.clock.vision += t.elapsed();
        // what stands in the private part is as private as its text
        match self.spotlight_part(f)? {
            Part::All => {}
            Part::Upper(r) => v.retain(|h| h.bounds.bottom() <= r.bottom()),
            Part::Nothing => v.clear(),
        }
        Ok(v)
    }

    /// Looks for a text or image target in one picture.
    pub(super) fn look(&mut self, t: &Target, f: &Frame) -> Result<Look> {
        if let Some(id) = &t.image {
            let hits = self.image_hits(id, f, t.region)?;
            // icons share shapes: one that fits clearly better is the one meant
            if let (None, [a, b, ..]) = (t.nth, &hits[..])
                && a.score - b.score >= 0.05 {
                    return Ok(Look::One(a.bounds, true));
                }
            let mut v: Vec<Rect> = hits.into_iter().map(|h| h.bounds).collect();
            v.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap_or(std::cmp::Ordering::Equal));
            return Ok(match (v.len(), t.nth) {
                (0, _) => Look::None(Vec::new()),
                (_, Some(n)) => v.get(n as usize - 1).map_or(Look::None(Vec::new()), |r| Look::One(*r, true)),
                (1, _) => Look::One(v[0], true),
                _ => Look::Many(v.into_iter().map(|r| ("the image".into(), r)).collect()),
            });
        }
        let lines = self.lines(f)?;
        let at = Instant::now();
        let side = t.below.as_deref().map(Beside::Below).or(t.right_of.as_deref().map(Beside::RightOf));
        let Pick { found, sure } = pick::pick_beside(&lines, &self.query(t, f), side);
        self.clock.vision += at.elapsed();
        Ok(match found {
            Found::One(m) => Look::One(m.bounds, sure),
            Found::Ambiguous(v) => Look::Many(v.into_iter().map(|m| (pick::in_context(&m.line, m.bounds, &lines), m.bounds)).collect()),
            Found::None { .. } if is_locked(&lines, f) && self.u.says_locked(Duration::ZERO) != Some(false) => Look::Locked,
            Found::None { closest } => Look::None(closest),
        })
    }

    /// The box at `r` in `f` is in the same place one picture later. The pointer may start on its way meanwhile.
    pub(super) fn holds(&mut self, f: &Frame, r: Rect, ahead: Option<Spot>) -> Result<bool> {
        let is_newest = |u: &Unit| u.eyes.latest().is_some_and(|n| n.id() == f.id());
        if f.at().elapsed() >= self.pace.two_frames && is_newest(self.u) {
            return Ok(true);
        }
        let t = Instant::now();
        let (eyes, hands) = (self.u.eyes.clone(), self.hands.clone());
        let left = self.pace.two_frames.saturating_sub(f.at().elapsed());
        if let Some(s) = ahead {
            self.heads_for(s);
        }
        // moving the pointer changes nothing on the phone, so it needn't wait for the second picture
        let (next, sent) = std::thread::scope(|s| {
            let sent = ahead.map(|p| s.spawn(move || pipe::guarded(|| hands.point(p.point()))));
            (eyes.newer(f.id(), left), sent.map(|h| h.join()))
        });
        match sent {
            Some(Ok(Some(r))) => {
                self.clock.input += t.elapsed();
                r.map_err(|e| self.blame(e))?;
            }
            Some(_) => return Err(Error::new(Code::Internal, "The pointer could not be moved")),
            None => self.clock.wait += t.elapsed(),
        }
        // nothing newer came: true if there is nothing newer, unknown if the pictures are behind
        let Some(n) = next else { return Ok(is_newest(self.u)) };
        let same = !differs_in(Thumb::of(&**f), &*n, r, &self.path);
        self.feed(n);
        Ok(same)
    }

    /// Finds what an action points at, waiting for it to appear and to stop moving.
    pub(super) fn locate(&mut self, t: &Target, most: Duration, ahead: bool) -> Result<Spot> {
        if let Some(s) = self.fixed(t)? {
            return Ok(s);
        }
        let old = self.acted.as_ref().map(|(f, _)| f.clone());
        let tapped = match (&self.acted, self.cause) {
            (Some((_, at)), Cause::Tap(p)) => Some((p, *at)),
            _ => None,
        };
        self.reaction()?;
        let (start, end) = (Instant::now(), Instant::now() + most);
        let (mut looked, mut last_look) = (0, false);
        let mut miss = Look::None(Vec::new());
        loop {
            let f = self.now()?;
            if f.id() != looked {
                looked = f.id();
                miss = match self.look(t, &f)? {
                    // its words in another line: a line of its own may still come
                    Look::One(r, false) if start.elapsed() < self.pace.better.min(most) => Look::One(r, false),
                    Look::One(r, _) => {
                        // reading takes a while, and the screen may have moved meanwhile
                        self.now()?;
                        // a page can take most of a second to come in after a tap. The same button again is meant so
                        let coming = tapped.is_some_and(|(p, at)| !r.grow(r.h).contains(p) && old.as_ref().is_some_and(|o| at.elapsed() < self.unanswered(o, &f, p)));
                        if let Some(o) = &old
                            && (self.moved.elapsed() < self.pace.launch || coming)
                            && start.elapsed() < self.pace.settle_most.min(most)
                            && matches!(self.look(t, o)?, Look::One(p, _) if p.iou(&r) > 0.8)
                        {
                            // it stands where it stood before the last input: a new page may be about to cover it
                            looked = 0;
                            self.pump(Duration::from_millis(10))?;
                            continue;
                        }
                        let s = Spot::of(r, &f);
                        if self.holds(&f, r, ahead.then_some(s))? {
                            self.basis = Some(Basis::Seen(f));
                            self.core.trace.since(Stage::Locate, start);
                            return Ok(s);
                        }
                        // or it would go on like this up to the end of the whole call
                        if start.elapsed() >= most.max(self.pace.better) {
                            let what = t.text.as_ref().map_or_else(|| "The image".into(), |t| format!("Text matching '{t}'"));
                            return Err(Error::new(Code::WaitTimeout, format!("{what} was found, but it did not stand still for {} ms: it moves, or something moves over it. Nothing was done there", start.elapsed().as_millis())));
                        }
                        continue;
                    }
                    Look::Locked => return Err(locked()),
                    other => other,
                };
            }
            if matches!(miss, Look::One(..)) && start.elapsed() >= self.pace.better.min(most) {
                // nothing better came: look once more, and take it
                looked = 0;
                continue;
            }
            // two of the same on a screen that stands still won't become one
            let sure = matches!(miss, Look::Many(_)) && self.moved.elapsed() >= self.pace.no_reaction;
            if last_look {
                break;
            }
            if sure || Instant::now() >= end {
                // time may have gone into reading an old picture: the one of this moment decides
                last_look = true;
                continue;
            }
            let patience = if matches!(miss, Look::One(..)) { start + self.pace.better } else { end };
            self.pump(patience.min(end).saturating_duration_since(Instant::now()))?;
        }
        if matches!(miss, Look::None(_)) && self.u.says_locked(Duration::ZERO) == Some(true) {
            return Err(locked());
        }
        let what = t.text.as_ref().map_or_else(|| "the image".into(), |t| format!("text matching '{t}'"));
        let placed = t.below.as_ref().map(|l| format!("below '{l}'")).or_else(|| t.right_of.as_ref().map(|l| format!("right of '{l}'")));
        let what = placed.as_ref().map_or_else(|| what.clone(), |p| format!("{what} {p}"));
        Err(match miss {
            Look::Many(v) => {
                let map = self.last.as_ref().map(|f| self.map(f));
                let list = v.iter().take(5).map(|(l, r)| {
                    let [x, y, w, h] = map.map_or([0.0; 4], |m| m.shown(*r));
                    format!("{l} at [{}, {}]", x + w / 2.0, y + h / 2.0)
                });
                let why = match &placed {
                    Some(_) => format!("Which {what} is meant can't be told, with {} places about as likely: tap one by `at`", v.len()),
                    None => format!("{} places have {what}: choose with `nth`, `near` or `region`", v.len()),
                };
                Error::new(Code::AmbiguousTarget, why).closest(list.collect())
            }
            Look::None(c) => Error::new(Code::TargetNotFound, format!("No {what} on the screen")).closest(c),
            _ => Error::new(Code::TargetNotFound, format!("No {what} on the screen")),
        })
    }
}
