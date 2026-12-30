//! Where the next images go in a client's section. One [`Ring::place`] per reply; the client
//! counts the replies it has copied out, and that count frees them in order.

use std::collections::VecDeque;

const ALIGN: u64 = 64;

pub struct Ring {
    cap: u64,
    /// Positions only grow; `pos % cap` is the offset.
    head: u64,
    /// The head after each reply not copied out yet.
    live: VecDeque<u64>,
    tail: u64,
    issued: u64,
}

impl Ring {
    pub fn new(cap: u64) -> Ring {
        Ring { cap: cap / ALIGN * ALIGN, head: 0, live: VecDeque::new(), tail: 0, issued: 0 }
    }

    /// The client has copied `consumed` replies in all. A nonsense count can't free too much.
    pub fn consumed(&mut self, consumed: u64) {
        let still = self.issued.saturating_sub(consumed).min(self.live.len() as u64);
        while self.live.len() as u64 > still {
            self.tail = self.live.pop_front().unwrap_or(self.tail);
        }
        if self.live.is_empty() {
            // start over: the first pages are already committed and warm
            (self.head, self.tail) = (0, 0);
        }
    }

    /// Offsets for one reply's images, or None until the client has copied more out.
    pub fn place(&mut self, lens: &[u64]) -> Option<Vec<u64>> {
        let mut head = self.head;
        let mut out = Vec::with_capacity(lens.len());
        for &len in lens {
            let len = len.checked_next_multiple_of(ALIGN)?;
            let at = head % self.cap;
            // an image never wraps
            if at + len > self.cap {
                head += self.cap - at;
            }
            out.push(head % self.cap);
            head += len;
            if len > self.cap || head - self.tail > self.cap {
                return None;
            }
        }
        self.head = head;
        self.live.push_back(head);
        self.issued += 1;
        Some(out)
    }

    /// Whether these images fit an empty section.
    pub fn can_hold(&self, lens: &[u64]) -> bool {
        let sum = lens.iter().try_fold(0u64, |a, l| a.checked_add(l.checked_next_multiple_of(ALIGN)?));
        sum.is_some_and(|s| s <= self.cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_the_client_and_restarts_when_empty() {
        let mut r = Ring::new(1024);
        assert_eq!(r.place(&[500]), Some(vec![0]));
        assert_eq!(r.place(&[100, 100]), Some(vec![512, 640]));
        assert_eq!(r.place(&[400]), None, "would overwrite the first");
        assert_eq!(r.place(&[200]), Some(vec![768]));
        r.consumed(1);
        assert_eq!(r.place(&[400]), Some(vec![0]));
        assert_eq!(r.place(&[128]), None);
        r.consumed(4);
        assert_eq!(r.place(&[1024]), Some(vec![0]));
        assert!(!r.can_hold(&[1025]) && r.can_hold(&[512, 512]));
        assert_eq!(r.place(&[2000]), None);
        assert!(!r.can_hold(&[u64::MAX, 5]));
    }

    #[test]
    fn a_lying_client_frees_nothing_twice() {
        let mut r = Ring::new(1024);
        r.place(&[600]).unwrap();
        r.consumed(u64::MAX);
        r.place(&[600]).unwrap();
        r.consumed(0);
        assert_eq!(r.place(&[600]), None);
    }

    /// Random sizes and a client that lags: live spans never overlap.
    #[test]
    fn live_spans_never_overlap() {
        let mut seed = 7u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut r = Ring::new(4096);
        let mut live: VecDeque<Vec<(u64, u64)>> = VecDeque::new();
        let mut consumed = 0;
        for _ in 0..20_000 {
            let lens: Vec<u64> = (0..=rnd(3)).map(|_| rnd(1500)).collect();
            if let Some(at) = r.place(&lens) {
                let new: Vec<_> = at.iter().zip(&lens).map(|(a, l)| (*a, a + l)).collect();
                for (a, b) in &new {
                    assert!(*b <= 4096);
                    assert!(live.iter().flatten().all(|(c, d)| b <= c || a >= d || a == b || c == d));
                }
                live.push_back(new);
            }
            while !live.is_empty() && rnd(2) == 0 {
                live.pop_front();
                consumed += 1;
            }
            r.consumed(consumed);
        }
        assert!(consumed > 5_000);
    }
}
