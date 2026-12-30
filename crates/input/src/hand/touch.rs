//! Real fingers, while this PC is a touch screen.

use super::*;

impl Op<'_> {
    /// These are on the glass from here on.
    pub(super) fn glass(&self, at: [Option<Point>; glass::FINGERS]) -> Result<()> {
        at.iter().flatten().try_for_each(real)?;
        if !self.i.sink.touches() {
            return Err(Error::new(Code::PhoneNotReady, "This PC is no touch screen just now. Nothing was sent."));
        }
        let at = at.map(|p| p.map(|p| self.axes(p)));
        self.emit(|w| {
            w.last = Some(Instant::now());
            w.glass.set(at)
        })
    }

    /// All up, and then nothing there at all: without the second report iOS was not tried.
    pub(super) fn up(&self) -> Result<()> {
        if lock(&self.i.wire).glass.touched() {
            self.glass([None; glass::FINGERS])?;
        }
        self.emit(|_| glass::empty())
    }

    pub(super) fn play(&self, way: &[Vec<Point>], every: Duration) -> Result<()> {
        if way.iter().any(|at| at.len() > glass::FINGERS) {
            return Err(bad(format!("At most {} fingers.", glass::FINGERS)));
        }
        let mut due = Instant::now();
        for at in way {
            self.glass(std::array::from_fn(|i| at.get(i).copied()))?;
            // late ones follow later, never closer together
            due = (due + every).max(Instant::now() + every / 2);
            self.rest_until(due)?;
        }
        self.up()
    }
}
