//! Published pictures: one writer swaps references, any number of readers take them. Nobody waits
//! for anybody, and buffers go round instead of being allocated.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};
use std::time::{Duration, Instant};

use arc_swap::ArcSwapOption;
use capture::{OwnedFrame, Planes, decode};
use windows::Win32::System::Threading::{WaitOnAddress, WakeByAddressAll};

use crate::thumb;

pub use phone::Small as Thumb;

pub struct Pic {
    id: u64,
    at: Instant,
    taken: Option<Instant>,
    /// Pictures of an earlier session are never current.
    pub epoch: u64,
    /// Whole macroblocks. Always set once published.
    frame: Option<OwnedFrame>,
    /// Pixels of it that nobody is to see: left, right, top, bottom.
    crop: [usize; 4],
    thumb: Arc<Thumb>,
}

impl phone::Picture for Pic {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        self.at
    }
    fn taken(&self) -> Option<Instant> {
        self.taken
    }
    fn planes(&self) -> Planes<'_> {
        cut(self.coded(), self.crop)
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.thumb.luma, self.thumb.width, self.thumb.height)
    }
}

impl Pic {
    /// The picture as it was coded.
    pub fn coded(&self) -> Planes<'_> {
        self.frame.as_ref().expect("a published picture").planes()
    }
}

fn cut(p: Planes<'_>, [left, right, top, bottom]: [usize; 4]) -> Planes<'_> {
    Planes {
        y: &p.y[top * p.stride_y + left..],
        u: &p.u[top / 2 * p.stride_u + left / 2..],
        v: &p.v[top / 2 * p.stride_v + left / 2..],
        width: p.width - (left + right) as u32,
        height: p.height - (top + bottom) as u32,
        ..p
    }
}

const PICTURES: u64 = 8;
/// 5 s at the 60 pictures a second the phone sends at most.
const THUMBS: u64 = 304;

pub struct Store {
    newest: ArcSwapOption<Pic>,
    pictures: [ArcSwapOption<Pic>; PICTURES as usize],
    thumbs: Box<[ArcSwapOption<Thumb>]>,
    last_id: AtomicU64,
    /// The first picture of the newest session.
    first: AtomicU64,
    pub epoch: AtomicU64,
    /// Changes with every announcement; what waiters sleep on.
    bell: AtomicU32,
}

impl Default for Store {
    fn default() -> Self {
        Store {
            newest: ArcSwapOption::empty(),
            pictures: Default::default(),
            thumbs: (0..THUMBS).map(|_| ArcSwapOption::empty()).collect(),
            last_id: AtomicU64::new(0),
            first: AtomicU64::new(1),
            epoch: AtomicU64::new(0),
            bell: AtomicU32::new(0),
        }
    }
}

impl Store {
    /// The newest picture of the current session.
    pub fn newest(&self) -> Option<Arc<Pic>> {
        self.newest.load_full().filter(|p| p.epoch == self.epoch.load(Acquire))
    }

    pub fn recent(&self, id: u64) -> Option<Arc<Pic>> {
        self.pictures[(id % PICTURES) as usize].load_full().filter(|p| p.id == id)
    }

    pub fn thumbs(&self, from: Instant) -> Vec<Arc<Thumb>> {
        let last = self.last_id.load(Acquire);
        let mut v: Vec<_> = (last.saturating_sub(THUMBS - 1).max(1)..=last)
            .rev()
            .map_while(|id| self.thumbs[(id % THUMBS) as usize].load_full().filter(|t| t.id == id && t.at >= from))
            .collect();
        v.reverse();
        v
    }

    /// Of this session, oldest first.
    pub fn after(&self, id: u64) -> Vec<Arc<Thumb>> {
        if self.newest().is_none() {
            return Vec::new();
        }
        let last = self.last_id.load(Acquire);
        let mut v: Vec<_> = (last.saturating_sub(THUMBS - 1).max(id + 1).max(self.first.load(Acquire))..=last).rev().map_while(|id| self.thumbs[(id % THUMBS) as usize].load_full().filter(|t| t.id == id)).collect();
        v.reverse();
        v
    }

    /// Wakes everyone in [`Store::wait`].
    pub fn ring(&self) {
        self.bell.fetch_add(1, SeqCst);
        // SAFETY: only the address is used
        unsafe { WakeByAddressAll(self.bell.as_ptr().cast()) };
    }

    /// Take this before looking at anything, then `wait` with it: a change in between ends the wait.
    pub fn bell(&self) -> u32 {
        self.bell.load(SeqCst)
    }

    pub fn wait(&self, seen: u32, most: Duration) {
        let ms = most.as_micros().div_ceil(1000).min(60_000) as u32;
        // SAFETY: both point at 4 valid bytes for the whole call
        let _ = unsafe { WaitOnAddress(self.bell.as_ptr().cast(), (&raw const seen).cast(), 4, Some(ms)) };
    }

    /// Frees every buffer no reader holds. Ids go on from where they are.
    pub fn clear(&self) {
        self.newest.store(None);
        self.pictures.iter().for_each(|p| p.store(None));
        self.thumbs.iter().for_each(|t| t.store(None));
    }
}

/// `Arc`s that may still be held by a reader, for reuse once they are not.
struct Pool<T>(Vec<Arc<T>>);

impl<T> Pool<T> {
    fn put(&mut self, a: Option<Arc<T>>) {
        self.0.extend(a);
    }

    fn get(&mut self, new: impl FnOnce() -> T) -> Arc<T> {
        let free = self.0.iter_mut().position(|a| Arc::get_mut(a).is_some());
        let got = free.map(|i| self.0.swap_remove(i)).unwrap_or_else(|| Arc::new(new()));
        // after readers held many at once
        while self.0.len() > 4 && let Some(i) = self.0.iter_mut().position(|a| Arc::get_mut(a).is_some()) {
            self.0.swap_remove(i);
        }
        got
    }
}

/// The decode thread's end of a [`Store`].
pub struct Publisher {
    store: Arc<Store>,
    pics: Pool<Pic>,
    thumbs: Pool<Thumb>,
}

pub struct Published {
    pub black: bool,
    pub pic: Arc<Pic>,
}

impl Publisher {
    pub fn new(store: Arc<Store>) -> Publisher {
        Publisher { store, pics: Pool(Vec::with_capacity(16)), thumbs: Pool(Vec::with_capacity(16)) }
    }

    /// Makes it the newest. Readers see it now, but sleepers wake at [`Store::ring`].
    pub fn publish(&mut self, f: decode::Frame<'_>, at: Instant, taken: Option<Instant>, epoch: u64, crop: [usize; 4]) -> Published {
        let s = &self.store;
        let id = s.last_id.load(Relaxed) + 1;
        if s.newest.load().as_ref().is_none_or(|p| p.epoch != epoch) {
            s.first.store(id, Release);
        }
        let mut t = self.thumbs.get(|| Thumb { id, at, width: 0, height: 0, luma: Vec::new() });
        let black = {
            let t = Arc::get_mut(&mut t).expect("from the pool");
            let p = cut(f.planes(), crop);
            let (w, h) = (p.width as usize, p.height as usize);
            thumb::shrink(p.y, p.stride_y, w, h, &mut t.luma);
            (t.width, t.height) = thumb::size(w, h);
            (t.id, t.at) = (id, at);
            thumb::is_black(&t.luma, t.width, f.color().full_range)
        };
        let mut pic = self.pics.get(|| Pic { id, at, taken, epoch, frame: None, crop, thumb: t.clone() });
        {
            let p = Arc::get_mut(&mut pic).expect("from the pool");
            let frame = match p.frame.take() {
                Some(old) => f.take_into(old),
                None => f.take(),
            };
            (p.id, p.at, p.taken, p.epoch, p.frame, p.crop, p.thumb) = (id, at, taken, epoch, Some(frame), crop, t.clone());
        }
        let old_thumb = s.thumbs[(id % THUMBS) as usize].swap(Some(t));
        let old = s.pictures[(id % PICTURES) as usize].swap(Some(pic.clone()));
        s.newest.store(Some(pic.clone()));
        s.last_id.store(id, Release);
        self.pics.put(old);
        self.thumbs.put(old_thumb);
        Published { black, pic }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pool_never_hands_out_what_a_reader_holds() {
        let mut p = Pool(Vec::new());
        let held = Arc::new(1);
        p.put(Some(held.clone()));
        p.put(Some(Arc::new(2)));
        assert_eq!(*p.get(|| 3), 2);
        assert_eq!(*p.get(|| 3), 3);
        drop(held);
        assert_eq!(*p.get(|| 3), 1);
        (0..20).for_each(|i| p.put(Some(Arc::new(i))));
        p.get(|| 0);
        assert_eq!(p.0.len(), 4);
    }

    #[test]
    fn a_ring_between_looking_and_waiting_is_not_lost() {
        let s = Store::default();
        let seen = s.bell();
        s.ring();
        let t = Instant::now();
        s.wait(seen, Duration::from_secs(5));
        assert!(t.elapsed() < Duration::from_secs(1));
    }
}
