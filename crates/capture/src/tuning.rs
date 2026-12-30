//! Where the capture threads run.

use crate::options::Options;
use winbase::cpu::{self, Role};
use winbase::thread::{HotGuard, HotThread, Mmcss};

pub fn with_options(mut h: HotThread, o: &Options, mmcss_switch: bool) -> HotThread {
    if !o.pin_threads {
        h.cpus.clear();
    }
    if mmcss_switch && !o.mmcss {
        h.mmcss = Mmcss::None;
    }
    h
}

pub fn hot_usb_out(o: &Options) -> HotThread {
    with_options(HotThread::spinning().role(Role::MirrorUsbOut), o, true)
}

/// The thread that runs an ingest source: a performance core of its own.
pub fn hot_usb_in(o: &Options) -> HotThread {
    with_options(HotThread::spinning().role(Role::MirrorIngest), o, true)
}

/// The fastest logical processors, without the USB threads' own. Empty: anywhere.
pub fn decode_cpus() -> Vec<u32> {
    let (all, plan) = (cpu::topology(), cpu::plan());
    let best = all.iter().map(|c| c.efficiency_class).max().unwrap_or(0);
    let taken = |id| plan.idle.contains(&id) || plan.cpus(Role::MirrorIngest).contains(&id) || plan.cpus(Role::MirrorUsbOut).contains(&id);
    let ids: Vec<u32> = all.iter().filter(|c| c.efficiency_class == best && !taken(c.id)).map(|c| c.id).collect();
    if ids.len() < 4 { Vec::new() } else { ids }
}

pub fn hot_decode(o: &Options) -> HotThread {
    with_options(HotThread::spinning().cpus(&decode_cpus()), o, true)
}

pub fn log_hot(thread: &str, g: &HotGuard) {
    let r = g.report();
    if r.contains("failed") || r.contains("refused") {
        crate::warn!("{thread} thread: {r}");
    } else {
        crate::verbose!("{thread} thread: {r}");
    }
}
