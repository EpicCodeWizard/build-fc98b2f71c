//! Input paths must not allocate.

use smooth::{KeyConfig, KeyStream, ScrollConfig, Scroller, WINDOWS_TO_IOS};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local!(static COUNT: Cell<usize> = const { Cell::new(0) });

// SAFETY: every call goes to the system allocator unchanged; the counter does not allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|c| c.set(c.get() + 1));
        // SAFETY: the caller's contract is passed on
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: the caller's contract is passed on
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[test]
fn events_and_reports_do_not_allocate() {
    let mut keys = KeyStream::new(KeyConfig { shortcuts: WINDOWS_TO_IOS, ..Default::default() });
    let mut scroll = Scroller::new(ScrollConfig::default());
    let before = COUNT.get();
    for i in 0..10_000u64 {
        let _ = keys.key((i * 7 % 256) as u8, i % 3 != 0, i);
        keys.next(i);
        scroll.wheel(i as i32 % 90 - 30, i * 8_000);
        scroll.pan(i as i32 % 40, i * 8_000);
        scroll.next(i * 8_000);
    }
    keys.resync(0, |_| false);
    keys.finish(0);
    assert_eq!(COUNT.get(), before);
}
