//! What the decode thread passes on to a recorder: the phone's own pictures, except while the screen holds something
//! private. After that, and at the start, the video begins again with a whole picture of ours ([`crate::h264`]), since the
//! phone's next ones build on pictures that must not be in the file.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use capture::nal::{NAL_IDR, NAL_SPS};
use capture::qpc::{freq, qpc};
use phone::Private;

use crate::flow::Au;
use crate::h264::{Place, Sets, Sps, nals, units};
use crate::mp4::VideoFormat;
use crate::record::{Item, Tap};
use crate::store::Pic;

/// How the file can go on.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Only with a whole picture.
    Closed,
    /// With the phone's next one as it is.
    Open,
    /// With the phone's next one, counted from this place.
    From(Place),
}

pub struct Feed {
    sets: Sets,
    /// The set of the phone, and the same without its cut.
    whole_sps: (Vec<u8>, Vec<u8>),
    /// What the decoder gets when that is not the phone's own bytes.
    scratch: Vec<u8>,
    format: Option<Arc<VideoFormat>>,
    /// The newest picture, and what it decoded to unless it was passed over.
    last: Option<Au>,
    shown: Option<Arc<Pic>>,
    tap: Option<Arc<Tap>>,
    state: State,
    /// The private time it knows of.
    count: u64,
    /// Pictures of ours so far, and the last one's time and what it showed.
    ours: u32,
    slide: Option<(u64, u64)>,
}

/// A stream that can't be renumbered is shown as one picture of ours a second, until the phone sends a whole one.
fn slide_every() -> u64 {
    freq()
}

impl Feed {
    pub fn new() -> Feed {
        Feed {
            sets: Sets::default(),
            whole_sps: Default::default(),
            scratch: Vec::new(),
            format: None,
            last: None,
            shown: None,
            tap: None,
            state: State::Closed,
            count: 0,
            ours: 0,
            slide: None,
        }
    }

    /// The bytes to decode for `au`, or for its parameter sets alone. The decoder is to give whole macroblocks, which a
    /// picture of ours needs; what readers see is cut in [`Pic`].
    pub fn for_decoder<'a>(&'a mut self, au: &'a Au, sets_only: bool) -> &'a [u8] {
        let b = if sets_only { &au.buf[..au.params] } else { &au.buf[..] };
        if au.params == 0 && !au.idr {
            return b;
        }
        if self.sets.take(units(b)) {
            self.format = None;
        }
        if self.sets.sps.is_none_or(|s| s.crop == [0; 4]) || !units(b).any(|n| n[0] & 31 == NAL_SPS) {
            return b;
        }
        if self.whole_sps.0 != self.sets.sps_nal {
            let Some(w) = Sps::uncropped(&self.sets.sps_nal) else { return b };
            self.whole_sps = (self.sets.sps_nal.clone(), w);
        }
        self.scratch.clear();
        for n in units(b) {
            self.scratch.extend_from_slice(&[0, 0, 0, 1]);
            self.scratch.extend_from_slice(if n[0] & 31 == NAL_SPS { &self.whole_sps.1 } else { n });
        }
        &self.scratch
    }

    /// Pixels to cut off a decoded picture of this size: left, right, top, bottom.
    pub fn crop(&self, w: u32, h: u32) -> [usize; 4] {
        match self.sets.sps {
            Some(s) if s.coded() == (w as usize, h as usize) => s.crop,
            _ => [0; 4],
        }
    }

    /// It has to look again soon, also when no picture comes: the file waits for the screen to be public, or a private time
    /// may begin and end.
    pub fn waits(&self) -> bool {
        self.tap.as_ref().is_some_and(|t| self.state == State::Closed || t.guarded())
    }

    /// The newest private time. After each, the recorder has dropped what was not yet written: the video begins again.
    fn private(&mut self, tap: &Tap) -> Option<Private> {
        let p = tap.private();
        let count = p.map_or(0, |p| p.count);
        if count != self.count {
            (self.count, self.state, self.slide) = (count, State::Closed, None);
        }
        p
    }

    /// Takes over a picture that was decoded or passed over. Gives back a buffer.
    pub fn add(&mut self, au: Au, shown: Option<Arc<Pic>>, slot: &ArcSwapOption<Tap>) -> Option<Vec<u8>> {
        self.follow(slot);
        let old = self.last.replace(au);
        self.shown = shown;
        self.give();
        old.map(|a| a.buf)
    }

    pub fn follow(&mut self, slot: &ArcSwapOption<Tap>) {
        let now = slot.load();
        if now.as_ref().map(Arc::as_ptr) != self.tap.as_ref().map(Arc::as_ptr) {
            self.tap = now.clone();
            (self.state, self.slide) = (State::Closed, None);
        }
    }

    /// No picture came for a moment: a still screen sends none, also when it is public again.
    pub fn idle(&mut self, slot: &ArcSwapOption<Tap>) {
        self.follow(slot);
        let Some(tap) = self.tap.clone() else { return };
        let p = self.private(&tap);
        // The one that was here when the screen was found public is what it was found by. One that was handed over later,
        // but came before, is not: nobody has seen what it shows.
        let public = |a: &Au| p.is_none_or(|p| p.until.is_some_and(|u| a.shown > u || a.came <= u));
        if self.state == State::Closed && self.last.as_ref().is_some_and(public) {
            self.begin(&tap, qpc());
        }
    }

    fn give(&mut self) {
        let Some(tap) = self.tap.clone() else { return };
        let p = self.private(&tap);
        let Some(au) = &self.last else { return };
        let at = au.at;
        if at < tap.zero || p.is_some_and(|p| p.covers(au.shown)) {
            self.state = State::Closed;
            return;
        }
        let whole = au.idr || units(&au.buf[au.params..]).any(|n| n[0] & 31 == NAL_IDR);
        let state = if whole { State::Open } else { self.state };
        let data = match state {
            State::Closed => return self.begin(&tap, at),
            State::Open => Some(units(&au.buf).map(<[u8]>::to_vec).collect()),
            State::From(base) => self.sets.follow(&nals(&au.buf), base),
        };
        let Some(data) = data else { return self.begin(&tap, at) };
        self.state = state;
        let Some(format) = self.format() else { return };
        tap.send(Item::Phone { nals: data, at, whole, format });
        self.moment(&tap, at);
    }

    /// Goes on with a whole picture of ours, in place of the last one that came.
    fn begin(&mut self, tap: &Tap, at: u64) {
        self.state = State::Closed;
        let (Some(pic), Some(au)) = (self.shown.clone(), &self.last) else { return };
        let place = self.sets.place(units(&au.buf));
        let (Some(sps), Some(format)) = (self.sets.sps, self.format()) else { return };
        let id = phone::Picture::id(&*pic);
        if place.is_none() && self.slide.is_some_and(|(t, i)| i == id || at.saturating_sub(t) < slide_every()) {
            return;
        }
        self.slide = Some((at, id));
        self.ours += 1;
        tap.send(Item::Ours { pic, sps, at, n: self.ours, format });
        self.state = place.map_or(State::Closed, State::From);
        self.moment(tap, at);
    }

    fn format(&mut self) -> Option<Arc<VideoFormat>> {
        if self.format.is_none() {
            let (sps, phones) = (self.sets.sps_nal.clone(), self.sets.pps_nal.clone());
            if sps.is_empty() || phones.is_empty() {
                return None;
            }
            self.format = Some(Arc::new(match self.sets.sps {
                Some(s) => {
                    let ((w, h), c) = (s.coded(), s.crop);
                    VideoFormat { sps, pps: vec![phones, s.our_pps()], width: (w - c[0] - c[1]) as u32, height: (h - c[2] - c[3]) as u32 }
                }
                // one that can't be read: only the phone's own whole pictures can begin the video
                None => {
                    let p = phone::Picture::planes(&**self.shown.as_ref()?);
                    VideoFormat { sps, pps: vec![phones], width: p.width, height: p.height }
                }
            }));
        }
        self.format.clone()
    }

    fn moment(&self, tap: &Tap, at: u64) {
        if let (true, Some(pic)) = (tap.film > 0, &self.shown) {
            tap.moment(pic, at);
        }
    }
}
