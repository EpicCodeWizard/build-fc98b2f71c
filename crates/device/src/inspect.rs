//! [`phone::Inspect`] for a real phone: each function in its own file, joined here.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use phone::*;
use proto::Result;

use crate::link::run;
use crate::steps::Steps;
use crate::Phone;

impl Inspect for Phone {
    fn overview(&self) -> Result<Overview> {
        run(self.whole())
    }

    fn battery_health(&self) -> Result<BatteryHealth> {
        run(self.battery_numbers())
    }

    fn running(&self, bundle_id: &str) -> Result<Running> {
        run(self.is_running(bundle_id))
    }

    fn running_apps(&self) -> Result<Vec<RunningApp>> {
        run(self.all_running())
    }

    fn app_sizes(&self, most: Duration) -> Result<AppSizes> {
        run(self.sizes(most))
    }

    fn one_app(&self, bundle_id: &str) -> Result<Option<OneApp>> {
        self.look_up_one(bundle_id)
    }

    fn places(&self) -> Result<Vec<(String, Place)>> {
        Ok(crate::home::places(&self.home_screen()?))
    }

    fn front(&self) -> Result<Arc<dyn Front>> {
        Ok(self.front.get(&self.link)?)
    }

    fn log_steps(&self, filter: LogFilter) -> Result<Box<dyn StepLog>> {
        Ok(Box::new(Steps::open(self.link.clone(), filter)?))
    }

    fn list(&self, ask: &FileAsk) -> Result<Listing> {
        run(self.find_files(ask))
    }

    fn pull_some(&self, ask: &FileAsk, to: &Path, how: &PullHow, stop: &dyn Fn() -> bool) -> Result<Pulled> {
        run(self.copy_files(ask, to, how, stop))
    }

    fn crash_short(&self, ask: &CrashAsk, stop: &dyn Fn() -> bool) -> Result<Vec<CrashShort>> {
        run(self.crashes_of(ask, stop))
    }
}

impl Phone {
    /// By how much the phone's clock is ahead of this PC's, and how far that may be off, in ms.
    pub fn clock_ahead(&self) -> Result<(i64, i64)> {
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
        let (v, t0, t1) = run(self.link.lockdown(async |l| {
            let t0 = now();
            Ok((l.get_value(Some("TimeIntervalSince1970"), None).await?, t0, now()))
        }))?;
        let whole = v.as_signed_integer().map(|i| i as f64).or(v.as_real().filter(|r| r.fract() == 0.0));
        // without a fraction it is anywhere in that second
        let (t, off) = match whole {
            Some(t) => (t + 0.5, 0.5),
            None => (v.as_real().filter(|r| r.is_finite()).ok_or_else(|| crate::error::garbled().error())?, 0.0),
        };
        Ok((((t - (t0 + t1) / 2.0) * 1000.0) as i64, ((off + (t1 - t0) / 2.0) * 1000.0).ceil() as i64))
    }

    /// How the stream of [`Inspect::front`] did, while somebody holds it.
    pub fn front_counts(&self) -> Option<crate::FrontCounts> {
        self.front.counts()
    }
}
