//! What a stranger on the network can make the receiver spend, before any PIN.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use airplay::protocol::plistv;

/// Counts what is in use, and the most there was.
struct Meter;
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: hands everything to the system's allocator
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        MOST.fetch_max(NOW.fetch_add(l.size(), SeqCst) + l.size(), SeqCst);
        // SAFETY: the caller's promise
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), SeqCst);
        // SAFETY: the caller's promise
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static METER: Meter = Meter;

/// A binary plist of these objects, the last one on top. References take one byte.
fn plist(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut b = b"bplist00".to_vec();
    let mut at = Vec::new();
    for o in objects {
        at.extend((b.len() as u16).to_be_bytes());
        b.extend(o);
    }
    let table = b.len() as u64;
    b.extend(at);
    b.extend([0, 0, 0, 0, 0, 0, 2, 1]);
    [objects.len() as u64, objects.len() as u64 - 1, table].iter().for_each(|n| b.extend(n.to_be_bytes()));
    b
}

fn list(items: Vec<u8>) -> Vec<u8> {
    [&[0xaf, 0x11][..], &(items.len() as u16).to_be_bytes(), &items].concat()
}

// one test: the meter is for the whole process
#[test]
fn shared_and_circular_lists_are_refused_before_they_unfold() {
    let level = |n: u8, wide| std::iter::once(vec![0x09]).chain((0..n).map(|i| list(vec![i; wide]))).collect::<Vec<_>>();
    let text = [&[0x5f, 0x11, 0x40, 0][..], &[b'x'; 0x4000]].concat();
    let dict = |i: u8| [&[0xdf, 0x10, 100][..], &[0; 100], &[i; 100]].concat();
    let bombs = [
        ("100^9 items", plist(&level(9, 100))),
        ("200^30 items", plist(&level(30, 200))),
        ("4000 times 16 KB", plist(&[text, list(vec![0; 4000])])),
        ("dictionaries", plist(&[vec![0x51, b'k'], dict(0), dict(1), dict(2), dict(3)])),
        ("itself", plist(&[list(vec![0])])),
        ("each other", plist(&[list(vec![1; 50]), list(vec![0; 50])])),
        ("too deep", plist(&level(40, 1))),
    ];
    for (what, b) in &bombs {
        assert!(b.len() < plistv::MAX_BODY, "{what} gets past the size limit");
        MOST.store(NOW.load(SeqCst), SeqCst);
        let (before, t) = (NOW.load(SeqCst), Instant::now());
        assert!(plistv::parse(b).is_err(), "{what}");
        assert!(t.elapsed() < Duration::from_millis(200), "{what}: {:?}", t.elapsed());
        let used = MOST.load(SeqCst) - before;
        assert!(used < 64 << 10, "{what}: {used} bytes");
    }
    // sharing is no crime: writers do it with equal strings
    let ok = plist(&[vec![0x51, b'k'], list(vec![0; 100]), list(vec![1; 10])]);
    assert_eq!(plistv::parse(&ok).unwrap().as_array().unwrap().len(), 10);
}
