//! Once warm, a picture costs no heap allocation of ours. (libavcodec's own small ones are C.)
//! Alone in its file: the count is for the whole process.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::time::Duration;

use eyes::{Camera, Config, Heat, Pace, Source};
use phone::Eyes;

struct Counting;
static COUNT: AtomicU64 = AtomicU64::new(0);

// SAFETY: hands everything to the system allocator
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.fetch_add(1, Relaxed);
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
    let before = COUNT.load(SeqCst);
    let first = last;
    while last < first + 300 {
        last = c.newer(last, Duration::from_secs(5)).expect("pictures").id();
    }
    let n = COUNT.load(SeqCst) - before;
    assert!(n <= 5, "{n} allocations in {} pictures", last - first);
}
