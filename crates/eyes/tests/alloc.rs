//! Once warm, a picture costs no heap allocation of ours. (libavcodec's own small ones are C.)
//! Alone in its file: the count is for the whole process.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::*};
use std::time::Duration;

use eyes::{Camera, Config, Heat, Pace, Source};
use phone::Eyes;

struct Counting;
static COUNT: AtomicU64 = AtomicU64::new(0);
/// How large the newest ones were, for whoever has to find them.
static SIZES: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];

// SAFETY: hands everything to the system allocator
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let n = COUNT.fetch_add(1, Relaxed);
        SIZES[n as usize % SIZES.len()].store(l.size(), Relaxed);
        // SAFETY: the caller's promise
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: the caller's promise
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn a_picture_costs_no_allocation() {
    let dir = common::TempDir::new("alloc");
    let mut s = common::Stream::default();
    for i in 0..4 {
        s.whole(60 + i * 40, 0).same(29);
    }
    let file = dir.0.join("a.h264");
    std::fs::write(&file, &s.data).unwrap();
    let c = Camera::new(Config { source: Source::Replay { file, pace: Pace::Times(4.0), repeat: true }, ..Config::default() });
    c.set_heat(Heat::Hot);
    c.wake().unwrap();
    // the thumb ring fills once
    let mut last = c.newer(320, Duration::from_secs(20)).expect("pictures").id();
    // Buffers go round, and there are as many as were ever under way at once: on a busy PC, where the decoder falls behind, one
    // more is made now and then, and a thread may need something once. What a picture itself costs, or only a whole one, comes in
    // every such stretch, as the stream begins anew after 120.
    let (first, mut before) = (last, COUNT.load(SeqCst));
    let mut since = last;
    while last < since + 300 {
        last = c.newer(last, Duration::from_secs(5)).expect("pictures").id();
        let n = COUNT.load(SeqCst);
        if n != before {
            let sizes: [usize; 16] = std::array::from_fn(|i| SIZES[i].load(Relaxed));
            assert!(last < first + 6000, "never 300 pictures without an allocation; {n} in all, the newest of these sizes: {sizes:?}");
            (since, before) = (last, n);
        }
    }
}
