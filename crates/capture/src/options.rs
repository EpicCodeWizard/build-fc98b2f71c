//! What a capture session can be asked for.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// What other threads can tell a running session.
#[derive(Debug, Default)]
pub struct Control {
    /// The USB threads spin. Otherwise every wait blocks.
    pub hot: AtomicBool,
    /// Give up connecting. A session that streams stops by the flag passed to `run`.
    pub cancel: AtomicBool,
    /// The decoder is behind: the phone gets no NEED, so sends no picture, until this clears.
    pub hold: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ingest {
    Valeria,
    Replay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbWait {
    /// Block until a read completes.
    Block,
    Spin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbPoll {
    /// libusb0's async reap (one kernel call per poll).
    Lib,
    /// Own read ioctls; an empty poll only reads the OVERLAPPED status in user mode.
    User,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub ingest: Ingest,
    pub replay_path: PathBuf,
    /// Raw H.264 only: it has no times of its own.
    pub replay_fps: f64,
    /// 2 plays twice as fast, infinity without waiting.
    pub replay_speed: f64,
    pub replay_stall_every: u32,
    pub replay_stall_ms: u32,
    pub replay_loop: bool,
    /// Flat serial of the phone to use; empty = the first one.
    pub udid: String,
    /// 0 = native.
    pub req_width: u32,
    pub req_height: u32,
    pub fit_w: u32,
    pub fit_h: u32,
    pub size_scale: f64,
    pub video_only: bool,
    /// Apple's demo status bar. Off: the phone keeps its real one and honours the size.
    pub valeria_flag: bool,
    pub ping_a: u32,
    pub usb_queue_depth: u32,
    pub usb_xfer_kb: u32,
    pub usb_wait: UsbWait,
    pub usb_poll: UsbPoll,
    pub mmcss: bool,
    pub pin_threads: bool,
    pub record_path: Option<PathBuf>,
    /// None: `usb_wait` decides alone, and nothing is ever held back.
    pub control: Option<Arc<Control>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            ingest: Ingest::Valeria,
            replay_path: PathBuf::new(),
            replay_fps: 60.0,
            replay_speed: 1.0,
            replay_stall_every: 0,
            replay_stall_ms: 0,
            replay_loop: false,
            udid: String::new(),
            req_width: 0,
            req_height: 0,
            fit_w: 0,
            fit_h: 0,
            size_scale: 1.0,
            video_only: true,
            valeria_flag: false,
            ping_a: 0,
            usb_queue_depth: 12,
            usb_xfer_kb: 64,
            usb_wait: UsbWait::Block,
            usb_poll: UsbPoll::Lib,
            mmcss: true,
            pin_threads: true,
            record_path: None,
            control: None,
        }
    }
}

impl Options {
    pub fn spins(&self) -> bool {
        match &self.control {
            Some(c) => c.hot.load(Relaxed),
            None => self.usb_wait == UsbWait::Spin,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.control.as_ref().is_some_and(|c| c.cancel.load(Relaxed))
    }

    pub fn session_config(&self) -> crate::valeria::session::SessionConfig {
        crate::valeria::session::SessionConfig {
            req_width: self.req_width,
            req_height: self.req_height,
            valeria_flag: self.valeria_flag,
            video_only: self.video_only,
            ping_a: self.ping_a,
        }
    }
}
