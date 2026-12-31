//! Switches that look like Apple's. Pressed once at most, and only when it is known how they stand.

use super::answer::told;
use super::field::not_confirmed;
use super::*;
use vision::Switch;

/// One that waits for a server may take this long.
const TURNS: Duration = Duration::from_millis(4000);
/// It has to stay for so long: some go back when the server says no.
const STAYS: Duration = Duration::from_millis(1500);

/// Half of the lowest row that iOS has, in points: further from the switch's middle it can be the next row.
const HALF_ROW: f32 = 22.0;

/// Languages that are written from the right.
fn from_the_right(language: &str) -> bool {
    let l = language.to_ascii_lowercase();
    ["ar", "he", "iw", "fa", "ur", "yi", "ps", "sd", "ug", "ckb"].contains(&l.split(['-', '_']).next().unwrap_or(""))
}

/// The row beside `at` begins with the line `first`, and all its lines together are `name`.
fn wraps(first: &str, name: &str, at: &Rect, lines: &[TextLine]) -> bool {
    let Some(mut last) = lines.iter().find(|l| l.text == first && (l.bounds.center().1 - at.center().1).abs() < 2.0 * at.h) else { return false };
    let mut all = first.to_owned();
    loop {
        let b = last.bounds;
        let under = |l: &&TextLine| {
            let side = (l.bounds.x - b.x).abs().min((l.bounds.right() - b.right()).abs());
            side < 0.6 * b.h && (0.8..1.25).contains(&(l.bounds.h / b.h)) && (0.5 * b.h..2.0 * b.h).contains(&(l.bounds.center().1 - b.center().1))
        };
        let Some(next) = lines.iter().find(under).filter(|_| all.len() < name.len()) else { return all != first && vision::similarity(&all, name) >= 0.97 };
        all = format!("{all} {}", next.text);
        last = next;
    }
}

/// A place at the height `y` is in the row of the switch at `s`.
fn in_its_row(s: &Rect, y: f32, pt: f32) -> bool {
    (s.center().1 - y).abs() < HALF_ROW * pt
}

fn word(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

impl Exec<'_> {
    fn switches(&mut self, f: &Frame) -> Result<Vec<Switch>> {
        // an app may not know the phone's language, so only the languages from the right say something about it
        let hint = self.u.known_facts().and_then(|f| f.language).filter(|l| from_the_right(l)).map(|_| true);
        let lines = self.lines(f)?;
        let t = Instant::now();
        let mut v = vision::switches(&f.planes(), &lines, hint);
        self.clock.vision += t.elapsed();
        v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
        Ok(v)
    }

    /// The one switch that `t` means, in one picture. The inner error is what to say if it stays so.
    fn switch_in(&mut self, t: &Target, at: Option<(f32, f32)>, f: &Frame) -> Result<std::result::Result<Switch, Error>> {
        let all = self.switches(f)?;
        let map = self.map(f);
        if let Some(p) = at {
            // its row, or the switch itself
            let pt = vision::point_scale(size_of(f).0, size_of(f).1);
            let hit: Vec<_> = all.into_iter().filter(|s| in_its_row(&s.bounds, p.1, pt)).collect();
            return Ok(match <[Switch; 1]>::try_from(hit) {
                Ok([s]) => Ok(s),
                Err(_) => Err(Error::new(Code::TargetNotFound, "There is no switch that looks like Apple's in that row, or more than one. Nothing was pressed")),
            });
        }
        let name = t.text.as_deref().unwrap_or_default();
        let area = t.region.map(|r| map.native_rect(r));
        let lines = self.lines(f)?;
        let mut v: Vec<Switch> = all.iter().filter(|s| s.label.as_deref().is_some_and(|l| vision::similarity(l, name) >= 0.999 || wraps(l, name, &s.bounds, &lines))).filter(|s| area.is_none_or(|a| a.contains(s.bounds.center()))).cloned().collect();
        if let Some(near) = &t.near {
            let by: Vec<_> = lines.iter().filter(|l| vision::similarity(&l.text, near) >= 0.999).map(|l| l.bounds.center().1).collect();
            if let [y] = by[..] {
                v.sort_by(|a, b| (a.bounds.center().1 - y).abs().total_cmp(&(b.bounds.center().1 - y).abs()));
                v.truncate(1);
            }
        }
        if let Some(n) = t.nth {
            v = v.into_iter().skip(n as usize - 1).take(1).collect();
        }
        Ok(match v.len() {
            1 => Ok(v.remove(0)),
            0 => Err(Error::new(Code::TargetNotFound, format!("No switch that looks like Apple's belongs to '{name}'. If you see another kind, use `tap`. Nothing was pressed")).closest(pick::brief(all.into_iter().filter_map(|s| s.label).collect()))),
            n => Err(Error::new(Code::AmbiguousTarget, format!("{n} switches are called '{name}': choose with `nth`, `near` or `region`")).closest(v.iter().map(|s| map.shown(s.bounds)).map(|[x, y, w, h]| format!("{name} at [{}, {}]", x + w / 2.0, y + h / 2.0)).collect())),
        })
    }

    pub(super) fn set_switch(&mut self, t: &Target, on: bool, most: Duration) -> Result<()> {
        if t.image.is_some() {
            return Err(Error::new(Code::BadRequest, "A switch is named by the label of its row, or given with `at` or `element`"));
        }
        self.settle()?;
        let at = self.fixed(t)?.map(|s| s.p);
        let name = t.text.clone().unwrap_or_else(|| "The switch".into());
        let (s, f) = self.at_rest_switch(t, at, most)?;
        let Some(is) = s.on else {
            return Err(Error::new(Code::TargetNotFound, format!("Whether '{name}' is on can't be told: {}. Nothing was pressed: look at it, and use `tap` if it has to change", s.why)));
        };
        if is == on {
            self.notes.push(format!("{name}: {} already", word(on)));
            return Ok(());
        }
        let spot = Spot::of(s.bounds, &f);
        self.basis = Some(Basis::Seen(f.clone()));
        self.arrive_at(spot)?;
        self.press_at(spot, false, |h, p| h.tap(p, 1))?;
        self.step_aside();
        // the row may move, but its name stays
        let again = at.is_none().then(|| t.clone());
        let end = Instant::now() + TURNS.max(most);
        let (mut looked, mut since, mut last_look) = (f.id(), None::<Instant>, false);
        loop {
            let g = self.now()?;
            if g.id() != looked && (last_look || self.moved.elapsed() >= self.pace.two_frames) {
                looked = g.id();
                if let Some(p) = self.came_up(Some(&f))? {
                    return Err(Error::new(Code::Interrupted, format!("'{name}' was pressed, and it asks something. Nothing was answered. {}", told(&p))));
                }
                let now = match &again {
                    Some(t) => self.switch_in(t, None, &g)?,
                    None => self.switch_in(t, at, &g)?,
                };
                match now.map(|s| s.on) {
                    Ok(Some(v)) if v == on => {
                        since.get_or_insert_with(Instant::now);
                    }
                    Ok(Some(_)) if since.is_some() => return Err(not_confirmed(format!("'{name}' went {} and then back to {}. It was pressed once", word(on), word(!on)))),
                    // on its way
                    _ => {}
                }
            }
            if since.is_some_and(|t| t.elapsed() >= STAYS) {
                self.notes.push(format!("{name}: {} (was {})", word(on), word(!on)));
                return Ok(());
            }
            if last_look && since.is_none() {
                return Err(not_confirmed(format!("'{name}' was pressed once and did not go {}. It may be greyed out", word(on))));
            }
            if since.is_none() && Instant::now() >= end {
                // reading takes time, and the picture of this moment decides
                last_look = true;
                continue;
            }
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// The switch once nothing moves any more.
    fn at_rest_switch(&mut self, t: &Target, at: Option<(f32, f32)>, most: Duration) -> Result<(Switch, Frame)> {
        let end = Instant::now() + most;
        let (mut looked, mut miss, mut moved) = (0, None, false);
        loop {
            let f = self.now()?;
            if f.id() != looked {
                looked = f.id();
                match self.switch_in(t, at, &f)? {
                    // a knob on its way says nothing yet
                    Ok(s) if s.on.is_some() || Instant::now() >= end || self.moved.elapsed() >= self.pace.no_reaction => return Ok((s, f)),
                    Ok(_) => looked = 0,
                    Err(e) => miss = Some(e),
                }
                let row = match (at, &t.text) {
                    (Some(p), _) => Some(p.1),
                    (_, Some(n)) => self.lines(&f)?.iter().find(|l| vision::similarity(&l.text, n) >= 0.999).map(|l| l.bounds.y),
                    _ => None,
                };
                if miss.is_some() && !moved {
                    moved = true;
                    if self.uncover(row, 40.0)? {
                        looked = 0;
                        continue;
                    }
                }
            }
            if Instant::now() >= end
                && self.now()?.id() == looked
                && let Some(e) = miss
            {
                return Err(e);
            }
            self.pump(Duration::from_millis(50))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In rows of 44 points, the lowest there are. The next one may have no switch, and then nobody would notice.
    #[test]
    fn a_place_in_the_next_row_is_not_this_switch() {
        for pt in [2.0, 3.0] {
            for high in [28.0, 31.0] {
                let s = Rect::new(300.0 * pt, (122.0 - high / 2.0) * pt, 51.0 * pt, high * pt);
                assert!([101.0, 122.0, 143.0].iter().all(|y| in_its_row(&s, y * pt, pt)));
                assert!([99.0, 99.5, 144.5, 145.0].iter().all(|y| !in_its_row(&s, y * pt, pt)), "{high}");
            }
        }
    }

    #[test]
    fn a_name_of_two_lines_is_one_and_the_next_row_is_no_part_of_it() {
        let l = |t: &str, x: f32, y: f32| TextLine { text: t.into(), bounds: Rect::new(x, y, t.len() as f32 * 8.0, 17.0), confidence: 1.0, words: Vec::new() };
        let v = [l("Share my place with", 20.0, 100.0), l("the family", 20.0, 121.0), l("Low Power", 20.0, 170.0), l("Mode", 20.0, 217.0)];
        let at = |y: f32| Rect::new(300.0, y, 51.0, 31.0);
        assert!(wraps("Share my place with", "Share my place with the family", &at(104.0), &v));
        assert!(!wraps("Share my place with", "Share my place with friends", &at(104.0), &v));
        assert!(!wraps("Low Power", "Low Power Mode", &at(163.0), &v));
        assert!(!wraps("the family", "the family", &at(104.0), &v));
    }

    #[test]
    fn languages_from_the_right() {
        assert!(["ar", "he-IL", "fa_IR", "UR"].iter().all(|l| from_the_right(l)));
        assert!(["en", "de-DE", "arn", ""].iter().all(|l| !from_the_right(l)));
    }
}
