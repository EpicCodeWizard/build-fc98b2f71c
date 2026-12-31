//! What the agent gets to see: one view per result, and never the same image twice.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use phone::{Frame, VideoState};
use pipe::Answer;
use proto::wire::Image;
use proto::*;
use vision::{Rect, Template, TextLine, TextQuery, Thumb};

use crate::delta::{self, Delta};
use crate::memory::{Base, Map, Shown};
use crate::motion::{self, differs_in};
use crate::saved;
use crate::searching::{HIDDEN, LATE, Part, UPPER};
use crate::shots::Shot;
use crate::trace::Stage;
use crate::unit::{ON_ITS_SIDE, Unit, protected, unreadable};
use crate::{Ask, Core, lock, plan};

const REMINDER: &str = "You already have an image of this screen. You can read it directly.";
/// In a test on known numbers 254 of 286 were read exactly.
const DIGITS: &str = "Digits can be misread: check a code or number against a `zoom` image of it before you use it.";
const TEMPLATES: usize = 64;
/// Counted on, so that no id is ever given to a second one.
static SAVED: AtomicU64 = AtomicU64::new(1);

type Bytes = Image<Arc<[u8]>>;

pub fn image_of(s: &Shot) -> Bytes {
    Image { mime: s.mime.into(), width: s.width, height: s.height, data: s.data.clone() }
}

fn whole(f: &Frame) -> Rect {
    let p = f.planes();
    Rect::new(0.0, 0.0, p.width as f32, p.height as f32)
}

fn view(f: &Frame, u: &Unit) -> (View, Map) {
    let p = f.planes();
    let (width, height) = vision::fit(p.width, p.height, u.cfg.long_edge);
    (View { frame_id: f.id(), width, height, ..View::default() }, u.default_map(f))
}

fn add_lying(v: &mut View, u: &Unit, f: &Frame) {
    if let Some(l) = u.lying(f) {
        v.note = Some(v.note.take().map_or_else(|| l.clone(), |n| format!("{l}\n{n}")));
    }
}

fn lines_of(lines: &[TextLine], map: &Map) -> Vec<Line> {
    lines.iter().map(|l| Line { text: l.text.clone(), bounds: map.shown(l.bounds), confidence: (l.confidence * 100.0).round() / 100.0 }).collect()
}

/// The size of the picture of the whole screen that a client has, and the places in it.
fn held(f: &Frame, u: &Unit, small: bool) -> (u32, u32, Map) {
    let p = f.planes();
    let (w, h) = vision::fit(p.width, p.height, if small { u.cfg.long_edge / 2 } else { u.cfg.long_edge });
    (w, h, Map::new(whole(f), w, h))
}

/// The lines that lie in this part altogether.
fn within(lines: &[TextLine], part: Option<Rect>) -> Vec<TextLine> {
    lines.iter().filter(|l| part.is_none_or(|p| l.bounds.bottom() <= p.bottom())).cloned().collect()
}

impl Core {
    /// A new file with the screen in it, at full size: only its name goes to the agent.
    /// `seen` is what [`Unit::privates`] said before the picture was taken.
    pub(crate) fn save(&self, u: &Unit, f: &Frame, to: &str, seen: u64) -> Result<String> {
        let to = saved::place(to, &["png", "jpg", "jpeg"], winbase::local_now())?;
        if u.eyes.state() == VideoState::Black {
            return Err(protected());
        }
        let png = to.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let data: Arc<[u8]> = if png { u.photo(f)?.png()?.into() } else { u.shots.full(f)?.data };
        saved::write_new(&to, &data, &|| {
            u.may_show()?;
            // the last word is the phone's: it can have locked while the picture was made, and nobody has noticed
            u.is_open_now()?;
            u.awake.may_show(f)?;
            // one may have begun and ended while the picture was taken and written
            if u.privates() != seen {
                return Err(Error::new(Code::ProtectedScreen, "While the picture was taken, an action passed through a screen with private things on it. Nothing was saved: save it again"));
            }
            Ok(())
        })?;
        let p = f.planes();
        Ok(saved::told(&to, p.width, p.height, data.len()))
    }

    /// This client holds an image of exactly this screen, whether or not our pointer was still leaving it.
    fn has_image(&self, ask: &Ask, u: &Unit, f: &Frame) -> bool {
        let way = *lock(&u.way);
        self.sight(ask.client.id, &u.udid, |s| s.image().is_some_and(|i| i.frame == f.id() || motion::as_before(i.thumb(), &i.tints, &**f, &way)))
    }

    pub(crate) fn remember(&self, ask: &Ask, u: &Unit, f: &Frame, map: Map, image: bool) {
        self.sight(ask.client.id, &u.udid, |s| s.push(Shown::new(&**f, map, image)));
    }

    /// This is the whole screen, and the client has it now.
    fn keep_base(&self, ask: &Ask, u: &Unit, f: &Frame, map: Map, lines: Option<Arc<Vec<TextLine>>>) {
        let pointer = lock(&u.way).at();
        let base = lines.map(|lines| Base { shown: Shown::new(&**f, map, false), lines, pointer, told: 0 });
        self.sight(ask.client.id, &u.udid, |s| s.base = base);
    }

    /// What differs from the last whole view, if words can say all of it.
    fn changes(&self, ask: &Ask, u: &Unit, f: &Frame, mut v: View, map: Map) -> Result<Option<View>> {
        let Some(base) = self.sight(ask.client.id, &u.udid, |s| {
            s.wants_changes = true;
            s.base.clone()
        }) else {
            return Ok(None);
        };
        if base.told >= delta::MOST_IN_A_ROW {
            return Ok(None);
        }
        // no way of the pointer explains a change here: a tick can come up right where the tap was
        let Some(changed) = motion::changes(base.shown.thumb(), &**f, &motion::Path::default()) else { return Ok(None) };
        let pointer = [base.pointer, lock(&u.way).at()];
        // words name no colour. A caret is its own colour, and blinks
        let Some(tinted) = motion::recoloured(&base.shown.tints, &**f, &motion::Path::default()) else { return Ok(None) };
        if tinted.iter().any(|t| !delta::ignored(t, &changed, pointer, base.shown.size)) {
            return Ok(None);
        }
        let lines = u.read(f)?;
        let n = base.shown.frame;
        match delta::between(&base.lines, &lines, &changed, pointer, base.shown.size) {
            None => return Ok(None),
            Some(Delta::Same) => v.note = Some(format!("Same as frame {n}, the last whole view you got")),
            Some(Delta::Lines { gone, new }) => {
                let at = |r: Rect| map.shown(r).map(|x| x.to_string()).join(",");
                let gone = gone.iter().map(|i| format!("- {}", base.lines[*i].text));
                let new = new.iter().map(|i| format!("+ [{}] {}", at(lines[*i].bounds), lines[*i].text));
                v.note = Some(format!("Lines gone and new since frame {n}, the last whole view you got; the rest is as there"));
                v.text = Some(gone.chain(new).collect::<Vec<_>>().join("\n"));
            }
        }
        // what the whole would cost: a picture, or for a text client its lines with their places
        let whole = if self.memory(ask.client.id, |m| m.default_view) == Observe::Text { lines.iter().map(|l| l.text.len() + 18).sum::<usize>() / 4 } else { (v.width * v.height / 750) as usize };
        if !delta::clearly_less([&v.note, &v.text].into_iter().flatten().map(String::len).sum(), whole) {
            return Ok(None);
        }
        self.sight(ask.client.id, &u.udid, |s| s.base.iter_mut().for_each(|b| b.told += 1));
        self.remember(ask, u, f, map, false);
        Ok(Some(v))
    }

    /// The view at the end of a batch, or a plain look. `force`: an image even if the client has it.
    /// `area`, in pixels of the client's last view: only this part.
    pub(crate) fn observe(&self, ask: &Ask, u: &Unit, kind: Observe, force: bool, boxes: bool, area: Option<Region>) -> Result<(View, Option<Bytes>)> {
        u.may_look()?;
        let f = u.since_open(u.picture(ask.cancelled)?, ask.cancelled)?;
        if u.unasked_cover(&f)? {
            u.no_switcher()?;
            // whoever asks here takes it for a page of the app, and gives it whole
            return Err(Error::new(Code::ProtectedScreen, HIDDEN));
        }
        self.barred(ask.client.id, u)?;
        let f = u.presentable(f)?;
        let (mut v, i) = self.look(ask, u, &f, kind, force, boxes, area)?;
        if kind != Observe::None && u.eyes.state() != VideoState::Black {
            add_lying(&mut v, u, &f);
        }
        Ok((v, i))
    }

    /// A view of only this part of an open Spotlight. The picture is cut, and positions in it can be tapped.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upper_part(&self, ask: &Ask, u: &Unit, f: &Frame, r: Rect, kind: Observe, boxes: bool, v: &mut View) -> Result<Option<Bytes>> {
        match kind {
            Observe::Text | Observe::Elements => {
                let (_, map) = view(f, u);
                let lines = within(&u.read(f)?, Some(r));
                // things without text there are its rows, too: the lines are all there is to go by
                if boxes || kind == Observe::Elements { v.lines = lines_of(&lines, &map) } else { v.text = Some(vision::plain_text(&lines)) }
                self.remember(ask, u, f, map, false);
                Ok(None)
            }
            _ => {
                let (s, cut) = u.shots.zoom(f, r)?;
                (v.width, v.height) = (s.width, s.height);
                self.remember(ask, u, f, Map::new(cut, s.width, s.height), false);
                Ok(Some(image_of(&s)))
            }
        }
    }

    /// The view of this picture, which the caller has checked: a newer one could show something else.
    fn look(&self, ask: &Ask, u: &Unit, f: &Frame, kind: Observe, force: bool, boxes: bool, area: Option<Region>) -> Result<(View, Option<Bytes>)> {
        let (mut v, map) = view(f, u);
        if u.eyes.state() == VideoState::Black {
            v.note = Some(protected().detail);
            return Ok((v, None));
        }
        if let Some(r) = area {
            return self.part(ask, u, f, kind, boxes, r, v);
        }
        match kind {
            Observe::Small => {
                let way = *lock(&u.way);
                let has = |i: &Shown| i.frame == f.id() || !differs_in(i.thumb(), &**f, whole(f), &way);
                if !force && self.sight(ask.client.id, &u.udid, |s| s.known().is_some_and(has)) {
                    let full = self.has_image(ask, u, f);
                    let (w, h, map) = held(f, u, !full);
                    (v.unchanged, v.width, v.height) = (true, w, h);
                    self.sight(ask.client.id, &u.udid, |k| k.push(Shown::new(&**f, map, full).at_half(!full)));
                    return Ok((v, None));
                }
                let t = Instant::now();
                let s = u.shots.small(f)?;
                self.trace.since(Stage::Encode, t);
                let map = Map::new(whole(f), s.width, s.height);
                self.sight(ask.client.id, &u.udid, |k| k.push(Shown::new(&**f, map, false).at_half(true)));
                (v.width, v.height) = (s.width, s.height);
                Ok((v, Some(image_of(&s))))
            }
            Observe::Changes => {
                // the whole, in the form that this client takes
                let kind = match self.memory(ask.client.id, |m| m.default_view) {
                    d @ (Observe::Text | Observe::Elements) => d,
                    _ => Observe::Image,
                };
                // "unchanged since your last picture" is the ordinary answer here, and none is shorter
                if kind == Observe::Image && !force && self.has_image(ask, u, f) {
                    return self.look(ask, u, f, kind, false, false, None);
                }
                if let Some(told) = self.changes(ask, u, f, v, map)? {
                    return Ok((told, None));
                }
                self.look(ask, u, f, kind, true, kind == Observe::Text, None)
            }
            Observe::None => Ok((v, None)),
            Observe::Image => {
                if !force && self.has_image(ask, u, f) {
                    v.unchanged = true;
                    // the frame it names has to be one its coordinates can cite
                    self.remember(ask, u, f, map, true);
                    // the picture it holds is of this screen, so changes can be told against it from now on
                    if self.sight(ask.client.id, &u.udid, |s| s.wants_changes && s.base.is_none()) {
                        self.keep_base(ask, u, f, map, u.read(f).ok());
                    }
                    // words told since that picture no longer hold, and only we know that
                    if self.sight(ask.client.id, &u.udid, |s| s.base.as_mut().is_some_and(|b| std::mem::take(&mut b.told) > 0)) {
                        v.note = Some("What was told in words since that picture is undone: it is as in the picture".into());
                    }
                    return Ok((v, None));
                }
                let t = Instant::now();
                let s = u.shots.whole(f)?;
                self.trace.since(Stage::Encode, t);
                self.remember(ask, u, f, map, true);
                // if the words can't be read, there is nothing to tell changes against
                let wanted = self.sight(ask.client.id, &u.udid, |s| s.wants_changes);
                self.keep_base(ask, u, f, map, wanted.then(|| u.read(f).ok()).flatten());
                Ok((v, Some(image_of(&s))))
            }
            Observe::Text => {
                let lines = u.read(f)?;
                v.note = (!boxes && self.has_image(ask, u, f)).then(|| REMINDER.into());
                if boxes {
                    v.lines = lines_of(&lines, &map);
                } else {
                    v.text = Some(vision::plain_text(&lines));
                }
                self.remember(ask, u, f, map, false);
                // words don't show all: a client that takes pictures has not seen a switch in them
                if self.memory(ask.client.id, |m| m.default_view) == Observe::Text {
                    self.keep_base(ask, u, f, map, Some(lines));
                }
                Ok((v, None))
            }
            Observe::Elements => {
                let lines = u.read(f)?;
                v.note = self.has_image(ask, u, f).then(|| REMINDER.into());
                // on is to the left in these languages. An app that isn't translated stands the other way round: then it's unclear
                let mirrored = u.known_facts().and_then(|f| f.language).is_some_and(|l| ["ar", "he", "iw", "fa", "ur", "yi", "ps", "sd", "ug", "ckb"].contains(&l.to_ascii_lowercase().split(['-', '_']).next().unwrap_or("")));
                let found = vision::elements_in(&f.planes(), &lines, mirrored.then_some(true));
                v.elements = found.iter().map(|e| Element { id: e.id, kind: e.kind.as_str().into(), label: e.label.clone(), bounds: map.shown(e.bounds) }).collect();
                self.remember(ask, u, f, map, false);
                self.sight(ask.client.id, &u.udid, |s| {
                    s.elements_of = Some(Shown::new(&**f, map, false));
                    s.elements = found;
                });
                Ok((v, None))
            }
        }
    }

    /// A part of the screen, at the scale of the whole one.
    #[allow(clippy::too_many_arguments)]
    fn part(&self, ask: &Ask, u: &Unit, f: &Frame, kind: Observe, boxes: bool, r: Region, mut v: View) -> Result<(View, Option<Bytes>)> {
        let default = u.default_map(f);
        let given = self.sight(ask.client.id, &u.udid, |s| s.last().map(|s| s.map)).unwrap_or(default);
        let area = given.native_rect(r).intersect(&whole(f));
        if area.is_empty() {
            return Err(Error::new(Code::BadRequest, "`region` is outside the screen. It is [x, y, width, height] in pixels of the last image"));
        }
        match kind {
            Observe::None => Ok((v, None)),
            Observe::Image | Observe::Small => {
                let t = Instant::now();
                let (s, cut) = u.shots.part(f, area, kind == Observe::Small)?;
                self.trace.since(Stage::Encode, t);
                (v.width, v.height) = (s.width, s.height);
                self.remember(ask, u, f, Map::new(cut, s.width, s.height), false);
                Ok((v, Some(image_of(&s))))
            }
            Observe::Text => {
                let lines = u.reader().read_area(f, area).map_err(unreadable)?;
                if boxes {
                    v.lines = lines_of(&lines, &default);
                } else {
                    v.text = Some(vision::plain_text(&lines));
                }
                v.note = lines.iter().any(|l| l.text.chars().any(|c| c.is_ascii_digit())).then(|| DIGITS.into());
                self.remember(ask, u, f, default, false);
                Ok((v, None))
            }
            Observe::Elements | Observe::Changes => Err(Error::new(Code::BadRequest, "`region` goes with `image`, `small` or `text`")),
        }
    }

    pub(crate) fn screen(&self, ask: &Ask, a: ScreenArgs) -> Result<Answer> {
        for r in [a.zoom, a.region, a.save_template].into_iter().flatten() {
            if !plan::is_region(r) {
                return Err(Error::new(Code::BadRequest, "A region is [x, y, width, height] in pixels of the last image"));
            }
        }
        let u = self.choose(ask.client.id, a.phone.as_deref())?;
        if let Some(on) = a.demo {
            u.eyes.demo_bar(on)?;
            if u.demo.swap(on, Relaxed) != on {
                self.memory(ask.client.id, |m| m.told_demo = false);
            }
        }
        self.screen_ready(&u)?;
        let seen = u.privates();
        // it may have been unlocked, or connected, just now
        u.until_open(ask.cancelled)?;
        u.may_show()?;
        if self.cfg.blocked.in_force() {
            u.front.start(u.me.get().and_then(|w| w.upgrade()));
        }
        self.tell_allowed(ask.client.id, &u);
        self.barred(ask.client.id, &u)?;
        // looking is fine while the question is up, but the agent has to know
        let told = match self.heed_question(&u, false, ask.cancelled) {
            Ok(t) => t.map(str::to_owned),
            Err(e) if e.code == Code::PhoneNotReady => Some(format!("{}. {}", e.detail, e.user_action.unwrap_or_default())),
            Err(e) => return Err(e),
        };
        u.let_it_come(ask.cancelled);
        let f = u.since_open(u.picture(ask.cancelled)?, ask.cancelled)?;
        if u.unasked_cover(&f)? {
            u.no_switcher()?;
        }
        let f = u.presentable(f)?;
        if u.eyes.state() == VideoState::Black {
            return Err(protected());
        }
        let part = u.spotlight_part(&f, ask.client.id, u.idle_for(LATE))?;
        let upper = match part {
            Part::All => None,
            Part::Upper(r) => Some(r),
            Part::Nothing => return Err(Error::new(Code::ProtectedScreen, HIDDEN)),
        };
        if upper.is_some() && a.save_to.is_some() {
            return Err(Error::new(Code::ProtectedScreen, UPPER));
        }
        // what of an area may go out
        let allowed = |r: Rect| match upper {
            None => Ok(r),
            Some(u) if r.y < u.bottom() - 1.0 => Ok(r.intersect(&u)),
            _ => Err(Error::new(Code::ProtectedScreen, UPPER)),
        };
        let (mut v, map) = view(&f, &u);
        // regions are in pixels of what the client was shown last
        let given = self.sight(ask.client.id, &u.udid, |s| s.last().map(|s| s.map)).unwrap_or(map);
        let mut images = Vec::new();

        if let Some(to) = &a.save_to {
            v.note = Some(self.save(&u, &f, to, seen)?);
        } else if let Some(r) = a.save_template {
            let t = Template::cut(&f.planes(), allowed(given.native_rect(r))?).ok_or_else(|| Error::new(Code::BadRequest, "That area is too small or has nothing in it to recognise"))?;
            let mut all = lock(&u.templates);
            // those of clients that have gone stay while there is room, for when they connect again
            if all.len() >= TEMPLATES {
                all.retain(|_, (owner, _)| self.here.is_here(*owner));
            }
            if all.len() >= TEMPLATES {
                return Err(Error::new(Code::BadRequest, format!("There are {TEMPLATES} templates already")));
            }
            let id = format!("t{}", SAVED.fetch_add(1, Relaxed));
            all.insert(id.clone(), (ask.client.id, t));
            v.template = Some(id);
        } else if let Some(id) = a.diff {
            let boxes = |t: Thumb| vision::changed_boxes(t, Thumb::of(&*f));
            let old = self.sight(ask.client.id, &u.udid, |s| s.frame(id).map(|s| boxes(s.thumb())));
            let old = old.or_else(|| u.eyes.recent(id).filter(|r| u.awake.was_open(r.at())).map(|r| boxes(Thumb::of(&*r))));
            let old = old.ok_or_else(|| Error::new(Code::StaleFrame, format!("Frame {id} is too old to compare with")))?;
            v.changed = Some(old.into_iter().map(|r| map.shown(r)).collect());
        } else if let Some(r) = a.zoom {
            let (s, cut) = u.shots.zoom(&f, allowed(given.native_rect(r))?)?;
            (v.width, v.height) = (s.width, s.height);
            self.remember(ask, &u, &f, Map::new(cut, s.width, s.height), false);
            images.push(image_of(&s));
        } else if let Some(text) = &a.find {
            let q = TextQuery { region: a.region.map(|r| given.native_rect(r)), ..TextQuery::from(text.as_str()) };
            let hits = vision::find_all(&within(&u.read(&f)?, upper), &q);
            v.lines = hits.into_iter().map(|m| Line { text: m.line, bounds: map.shown(m.bounds), confidence: (m.score * 100.0).round() / 100.0 }).collect();
            v.note = v.lines.is_empty().then(|| "Not on this screen".into());
            self.remember(ask, &u, &f, map, false);
        } else {
            let default = self.memory(ask.client.id, |m| m.default_view);
            let (kind, boxes) = match a.detail {
                Some(Detail::Image) => (Observe::Image, false),
                Some(Detail::Small) => (Observe::Small, false),
                Some(Detail::Text) => (Observe::Text, a.boxes),
                Some(Detail::Elements) => (Observe::Elements, false),
                // a client that asked never to get images needs positions
                None if default == Observe::Text => (Observe::Text, true),
                None if default == Observe::Small => (Observe::Small, false),
                None if default == Observe::Elements => (Observe::Elements, false),
                None => (Observe::Image, false),
            };
            if let (Some(_), Observe::Text, Some(r)) = (upper, kind, a.region) {
                let lines = within(&u.reader().read_area(&f, allowed(given.native_rect(r))?).map_err(unreadable)?, upper);
                if boxes {
                    v.lines = lines_of(&lines, &map);
                } else {
                    v.text = Some(vision::plain_text(&lines));
                }
                v.note = lines.iter().any(|l| l.text.chars().any(|c| c.is_ascii_digit())).then(|| DIGITS.into());
                self.remember(ask, &u, &f, map, false);
            } else if let Some(r) = upper {
                images.extend(self.upper_part(ask, &u, &f, r, kind, boxes, &mut v)?);
            } else {
                let (shown, image) = self.look(ask, &u, &f, kind, a.force, boxes, a.region)?;
                v = shown;
                images.extend(image);
                if a.overlay && kind == Observe::Elements {
                    let found = self.sight(ask.client.id, &u.udid, |s| s.elements.clone());
                    images.push(image_of(&u.shots.overlay(&f, &found)?));
                }
            }
        }
        if v.note.as_ref().is_none_or(|n| !n.contains(ON_ITS_SIDE)) {
            add_lying(&mut v, &u, &f);
        }
        if upper.is_some() {
            v.note = Some(v.note.map_or(UPPER.into(), |n| format!("{UPPER}. {n}")));
        }
        if let Some(t) = told {
            v.note = Some(v.note.map_or(t.clone(), |n| format!("{t}. {n}")));
        }
        // it may have come up while this was made. What is not given out is not what the client has
        let moves = std::cell::Cell::new(false);
        let last = u.may_show().and_then(|()| u.last_look(Some(&f), ask.cancelled)).map(|m| moves.set(m));
        if let Err(e) = last.and_then(|()| u.is_open_now()).and_then(|()| self.barred(ask.client.id, &u)) {
            self.sight(ask.client.id, &u.udid, |s| *s = Default::default());
            if let Some(t) = &v.template {
                lock(&u.templates).remove(t);
            }
            return Err(e);
        }
        u.awake.showed(&f);
        if moves.get() {
            v.note = Some(v.note.map_or(crate::covers::MOVES.into(), |n| format!("{}. {n}", crate::covers::MOVES)));
        }
        self.trace.since(Stage::Screen, ask.at);
        Ok(Answer { images, ..Answer::json(&v)? })
    }
}
