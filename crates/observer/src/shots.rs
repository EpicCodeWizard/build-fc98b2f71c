//! Encoded images of recent pictures. Whoever needs one first makes it; a second one waits for the first.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use phone::Frame;
use proto::{Code, Error, Result};
use vision::{Encoded, Encoder, Rect};

use crate::lock;

#[derive(Clone)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub mime: &'static str,
    pub data: Arc<[u8]>,
}

impl From<Encoded> for Shot {
    fn from(e: Encoded) -> Shot {
        Shot { width: e.width, height: e.height, mime: e.mime, data: e.data.into() }
    }
}

type Slot = Arc<OnceLock<std::result::Result<Shot, String>>>;

pub struct Shots {
    edge: u32,
    quality: u8,
    recent: Mutex<VecDeque<(u64, Slot)>>,
    encoders: Mutex<Vec<Encoder>>,
}

impl Shots {
    pub fn new(edge: u32, quality: u8) -> Shots {
        Shots { edge, quality, recent: Mutex::default(), encoders: Mutex::default() }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Encoder) -> R) -> R {
        let mut e = lock(&self.encoders).pop().unwrap_or_default();
        let r = f(&mut e);
        lock(&self.encoders).push(e);
        r
    }

    pub fn forget(&self) {
        lock(&self.recent).clear();
    }

    /// The whole picture at the default size.
    pub fn whole(&self, f: &Frame) -> Result<Shot> {
        let slot = {
            let mut v = lock(&self.recent);
            match v.iter().find(|s| s.0 == f.id()) {
                Some(s) => s.1.clone(),
                None => {
                    if v.len() == 4 {
                        v.pop_front();
                    }
                    let s = Slot::default();
                    v.push_back((f.id(), s.clone()));
                    s
                }
            }
        };
        slot.get_or_init(|| self.with(|e| e.image(&f.planes(), self.edge, self.quality)).map(Shot::from)).clone().map_err(broken)
    }

    pub fn zoom(&self, f: &Frame, area: Rect) -> Result<(Shot, Rect)> {
        self.with(|e| e.zoom(&f.planes(), area, self.edge, self.quality)).map(|(e, r)| (e.into(), r)).map_err(broken)
    }

    pub fn overlay(&self, f: &Frame, elements: &[vision::Element]) -> Result<Shot> {
        self.with(|e| e.overlay(&f.planes(), elements, self.edge, self.quality)).map(Shot::from).map_err(broken)
    }
}

fn broken(e: String) -> Error {
    Error::new(Code::Internal, format!("The image could not be made: {e}"))
}
