//! How long the stages of recent actions took. Recording is two relaxed atomic writes.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Input,
    React,
    Settle,
    Locate,
    Read,
    Encode,
    View,
    Action,
    Batch,
    Screen,
    FirstInput,
    Renew,
}

const NAMES: [&str; 12] = ["input", "wait_for_reaction", "settle", "locate_target", "read_text", "encode_image", "make_view", "action", "batch", "screen_call", "request_to_first_input", "renew_mouse"];
const LEN: usize = 2048;

pub struct Trace {
    /// Stage + 1 in the top byte, microseconds below.
    ring: Box<[AtomicU64]>,
    next: AtomicUsize,
}

impl Default for Trace {
    fn default() -> Self {
        Trace { ring: (0..LEN).map(|_| AtomicU64::new(0)).collect(), next: AtomicUsize::new(0) }
    }
}

impl Trace {
    pub fn add(&self, s: Stage, d: Duration) {
        let i = self.next.fetch_add(1, Relaxed) % LEN;
        self.ring[i].store((s as u64 + 1) << 56 | (d.as_micros() as u64).min((1 << 56) - 1), Relaxed);
    }

    pub fn since(&self, s: Stage, t: Instant) -> Duration {
        let d = t.elapsed();
        self.add(s, d);
        d
    }

    /// Name, p50 and p95 in ms; slowest p95 first.
    pub fn slowest(&self) -> Vec<(String, f32, f32)> {
        let mut by: Vec<Vec<u64>> = vec![Vec::new(); NAMES.len()];
        for v in self.ring.iter().map(|v| v.load(Relaxed)).filter(|v| *v != 0) {
            by[(v >> 56) as usize - 1].push(v & ((1 << 56) - 1));
        }
        let mut out: Vec<_> = by
            .iter_mut()
            .zip(NAMES)
            .filter(|(v, _)| !v.is_empty())
            .map(|(v, n)| {
                v.sort_unstable();
                let at = |q: f32| v[((v.len() - 1) as f32 * q).round() as usize] as f32 / 1000.0;
                (n.to_string(), at(0.5), at(0.95))
            })
            .collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_per_stage_slowest_first() {
        let t = Trace::default();
        for i in 1..=100 {
            t.add(Stage::Input, Duration::from_millis(i));
            t.add(Stage::Encode, Duration::from_micros(i));
        }
        let s = t.slowest();
        assert_eq!((s[0].0.as_str(), s[1].0.as_str()), ("input", "encode_image"));
        assert!((s[0].1 - 50.5).abs() < 1.0 && (s[0].2 - 95.0).abs() < 1.0, "{s:?}");
        (0..5000).for_each(|_| t.add(Stage::Read, Duration::ZERO));
        assert_eq!(t.slowest().len(), 1);
    }
}
