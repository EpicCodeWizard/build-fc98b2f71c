//! How busy the CPU was, and how much of that was not us. A figure taken on a busy PC says little.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes};

/// Shares of all cores together, in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Load {
    pub total: f64,
    /// Without this process.
    pub others: f64,
}

/// Above this the figures are no baseline.
pub const BUSY: f64 = 10.0;
/// Windows counts in steps of 16 ms: a shorter stretch reads as idle or as full.
const LEAST: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub struct Clock {
    at: Instant,
    idle: u64,
    all: u64,
    own: u64,
}

fn n(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

impl Clock {
    pub fn now() -> Clock {
        let [mut idle, mut kernel, mut user, mut made, mut gone, mut k, mut u] = [FILETIME::default(); 7];
        // SAFETY: every pointer is to a live local; the handle is the pseudo handle of this process.
        let ok = unsafe {
            GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok()
                && GetProcessTimes(GetCurrentProcess(), &mut made, &mut gone, &mut k, &mut u).is_ok()
        };
        if !ok {
            return Clock { at: Instant::now(), idle: 0, all: 0, own: 0 };
        }
        // kernel time includes idle time
        Clock { at: Instant::now(), idle: n(idle), all: n(kernel) + n(user), own: n(k) + n(u) }
    }

    /// None when that was too short to tell.
    pub fn since(&self) -> Option<Load> {
        (self.at.elapsed() >= LEAST).then(|| Self::between(self, &Clock::now()))
    }

    fn between(a: &Clock, b: &Clock) -> Load {
        let all = b.all.saturating_sub(a.all);
        if all == 0 {
            return Load::default();
        }
        let busy = all.saturating_sub(b.idle.saturating_sub(a.idle));
        let share = |v: u64| v as f64 * 100.0 / all as f64;
        Load { total: share(busy), others: share(busy.saturating_sub(b.own.saturating_sub(a.own))) }
    }
}

/// The processor's own name.
pub fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        #[allow(unused_unsafe)]
        // SAFETY: every x86-64 processor has CPUID.
        let id = |leaf| unsafe { __cpuid(leaf) };
        if id(0x8000_0000).eax >= 0x8000_0004 {
            let b: Vec<u8> = (0x8000_0002..=0x8000_0004u32)
                .map(id)
                .flat_map(|r| [r.eax, r.ebx, r.ecx, r.edx])
                .flat_map(u32::to_le_bytes)
                .take_while(|&b| b != 0)
                .collect();
            return String::from_utf8_lossy(&b).split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    "unknown".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_work_is_not_others() {
        let at = Instant::now();
        let a = Clock { at, idle: 1000, all: 2000, own: 50 };
        let b = Clock { at, idle: 1600, all: 3000, own: 350 };
        assert_eq!(Clock::between(&a, &b), Load { total: 40.0, others: 10.0 });
        assert_eq!(Clock::between(&b, &b), Load::default());
        // the two clocks tick apart: never below zero
        assert_eq!(Clock::between(&a, &Clock { own: 5000, ..b }).others, 0.0);
    }

    #[test]
    fn it_reads_something() {
        assert!(Clock::now().all > 0 && Clock::now().since().is_none());
        assert!(!cpu_name().is_empty());
    }
}
