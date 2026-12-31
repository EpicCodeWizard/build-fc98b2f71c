//! What the simulated phone tells over USB beyond [`Device`]: what depends on its screen follows it, the rest is just enough
//! to test who asks for it.

use super::*;

/// Of the phone's life, not of ours: a restarted app has another.
fn pid(app: &str, starts: u32) -> u32 {
    let n = APPS.iter().position(|a| a.0 == app).unwrap_or(APPS.len()) as u32;
    300 + n + 100 * starts
}

impl Sim {
    /// How often the list of all apps was read.
    pub fn lists(&self) -> u32 {
        self.state().lists
    }

    /// SpringBoard says nothing more, as on a phone where its log has another form.
    pub fn quiet_front(&self, on: bool) {
        self.ui(|u| u.tells_front = !on);
    }

    /// The connection dies without a word: the log stays open, keeps what it said last, and says nothing more.
    pub fn stall_front(&self) {
        self.ui(|u| u.stalled = Some(Instant::now()));
    }
}

/// And how many lines were over before it was opened, if it is one that tells only of what comes after, and when that was.
struct SimFront(Sim, usize, Instant);

impl Drop for SimFront {
    fn drop(&mut self) {
        self.0.ui(|u| u.logs_open -= 1);
    }
}

impl SimFront {
    fn see<R>(&self, f: impl FnOnce(&[FrontApp]) -> R) -> R {
        self.0.ui(|u| f(&u.fronts))
    }
}

impl Front for SimFront {
    fn now(&self) -> FrontApp {
        self.see(|v| v.iter().skip(self.1).last().cloned().unwrap_or_default())
    }
    fn sure(&self) -> FrontApp {
        if self.0.ui(|u| u.tells_front && u.stalled.is_none()) { self.now() } else { FrontApp::Unknown }
    }
    fn heard(&self) -> Option<Instant> {
        self.0.ui(|u| {
            let last = || u.named.last().copied().max(u.other_line).filter(|t| *t >= self.2);
            u.stalled.or(u.front_silent).or_else(|| if u.front_lines.is_some() { last() } else { u.tells_front.then(Instant::now) })
        })
    }
    fn told(&self, mark: u64) -> Vec<(u64, Instant, FrontApp)> {
        self.0.ui(|u| (1..).zip(u.named.iter().zip(&u.fronts)).skip(mark as usize).map(|(n, (t, f))| (n, *t, f.clone())).collect())
    }
    fn mark(&self) -> u64 {
        self.see(|v| v.len() as u64)
    }
    fn wait(&self, mark: u64, most: Duration, pass: &dyn Fn(&FrontApp) -> bool, cancelled: &dyn Fn() -> bool) -> Option<FrontApp> {
        let end = Instant::now() + most;
        loop {
            if let Some(f) = self.see(|v| v.iter().skip(mark as usize).find(|f| pass(f)).cloned()) {
                return Some(f);
            }
            if Instant::now() >= end || cancelled() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Inspect for Sim {
    fn overview(&self) -> Result<Overview> {
        let (f, b, s) = (self.facts()?, self.battery()?, self.storage()?);
        let hold = self.state().ui.hold;
        Ok(Overview {
            name: Some(f.name),
            model: Some(f.model),
            ios: Some(f.ios),
            locked: f.locked,
            percent: Some(b.percent),
            charging: Some(b.charging && hold.is_none()),
            plugged_in: Some(true),
            full: Some(false),
            no_charge: hold,
            total_bytes: Some(s.total),
            free_bytes: Some(s.free),
            available_bytes: Some(s.free * 2),
            orientation: Some(self.orientation()?),
            language: f.language,
            locale: Some("en_US".into()),
            hours_24: Some(false),
            time_zone: Some("America/Los_Angeles".into()),
            time: f.time,
            udid: f.udid,
            bluetooth_address: f.bluetooth_address,
            missing: Vec::new(),
        })
    }
    fn battery_health(&self) -> Result<BatteryHealth> {
        Ok(BatteryHealth { cycles: Some(312), design_mah: Some(4325), full_mah: Some(3980), celsius: Some(27.0), millivolts: Some(4100) })
    }
    fn running(&self, bundle_id: &str) -> Result<Running> {
        let Some(app) = APPS.iter().find(|a| a.1 == bundle_id) else { return Ok(Running::No) };
        self.ui(|u| {
            let n = u.starts(app.0);
            match () {
                _ if !u.tells_running => Err(Error::new(Code::DeviceError, "This iPhone does not list its processes")),
                _ if u.recent.contains(&app.0) => Ok(Running::Yes(vec![pid(app.0, n)])),
                _ if !u.closed.contains(&app.0) => Ok(Running::No),
                _ if u.lingers => Ok(Running::Yes(vec![pid(app.0, n)])),
                _ if u.respawns => Ok(Running::Yes(vec![pid(app.0, n + 1)])),
                _ => Ok(Running::No),
            }
        })
    }
    fn running_apps(&self) -> Result<Vec<RunningApp>> {
        let all = |u: &mut Ui| APPS.iter().filter(|a| u.recent.contains(&a.0)).map(|a| RunningApp { bundle_id: a.1.into(), name: a.0.into(), pids: vec![pid(a.0, u.starts(a.0))], shared_name: false }).collect();
        Ok(self.ui(all))
    }
    fn front(&self) -> Result<Arc<dyn Front>> {
        if self.ui(|u| u.no_log) {
            return Err(Error::new(Code::DeviceError, "This iPhone does not say which app is in front"));
        }
        let from = self.ui(|u| {
            u.logs_open += 1;
            if u.front_anew { u.fronts.len() } else { 0 }
        });
        Ok(Arc::new(SimFront(self.clone(), from, Instant::now())))
    }
    /// As many MB as its name has letters.
    fn app_sizes(&self, _: Duration) -> Result<AppSizes> {
        let mut apps: Vec<_> = APPS.iter().map(|a| AppSize { bundle_id: a.1.into(), name: a.0.into(), app_bytes: a.0.len() as u64 * 1_000_000, data_bytes: Some(1000) }).collect();
        apps.sort_by_key(|a| std::cmp::Reverse(a.app_bytes));
        Ok(AppSizes { apps, not_asked: 0 })
    }
    fn one_app(&self, bundle_id: &str) -> Result<Option<OneApp>> {
        let twin = self.state().ui.twin.map(|n| (n, "com.example.twin"));
        let a = APPS.iter().chain(twin.as_ref()).find(|a| a.1 == bundle_id);
        let info = |a: &(&str, &str)| AppInfo { bundle_id: a.1.into(), name: a.0.into(), version: "1.0".into(), system: a.1.starts_with("com.apple"), file_sharing: false, executable: String::new() };
        Ok(a.map(|a| OneApp { info: info(a), app_bytes: Some(a.0.len() as u64 * 1_000_000), data_bytes: Some(1000) }))
    }
    /// The first two in the dock, the last in a folder, the one before nowhere.
    fn places(&self) -> Result<Vec<(String, phone::Place)>> {
        let n = APPS.len();
        let at = |i: usize| match i {
            0 | 1 => Some(phone::Place::Dock),
            i if i + 1 == n => Some(phone::Place::Folder(Some(2), "Work".into())),
            i if i + 2 == n => None,
            _ => Some(phone::Place::Page(1)),
        };
        Ok(APPS.iter().enumerate().filter_map(|(i, a)| Some((a.1.into(), at(i)?))).collect())
    }
    /// Each step says one line, `step 3`, of the process that is asked for.
    fn log_steps(&self, f: LogFilter) -> Result<Box<dyn StepLog>> {
        if f.process.is_none() && f.contains.is_none() {
            return Err(Error::new(Code::BadRequest, "The log needs a filter"));
        }
        Ok(Box::new(SimLog { process: f.process.unwrap_or_else(|| "Buddy".into()), contains: f.contains, lines: Mutex::default() }))
    }
    fn list(&self, ask: &FileAsk) -> Result<Listing> {
        let (all, photos) = (self.fitting(ask)?, in_photos(ask));
        let narrowed = ask.newest.is_some() || ask.since.is_some() || ask.matching.is_some();
        let mut l = Listing { files: all.len(), bytes: all.iter().map(|f| f.1).sum(), found: all.len(), counts_only: photos && !narrowed, ..Listing::default() };
        if !l.counts_only {
            let one = |(name, size): (String, u64)| FileItem { name, dir: false, size, made: Some("2026-12-27T09:41:00Z".into()), changed: None, parts: Vec::new() };
            l.items = all.into_iter().take(ask.limit.unwrap_or(20)).map(one).collect();
        }
        Ok(l)
    }
    fn pull_some(&self, ask: &FileAsk, to: &Path, how: &PullHow, stop: &dyn Fn() -> bool) -> Result<Pulled> {
        let all = self.fitting(ask)?;
        if in_photos(ask) && !how.confirm {
            return Err(Error::new(Code::NotPermitted, format!("These are the user's photos: {} files. Ask the user, then call again with `confirm: true`.", all.len())));
        }
        std::fs::create_dir_all(to).map_err(disk)?;
        let mut p = Pulled::default();
        for (name, bytes) in all {
            let dest = to.join(name.rsplit('/').next().unwrap_or(&name));
            if stop() {
                (p.ended, p.not_done) = (Some(Error::new(Code::Cancelled, "The copying was stopped.")), vec![name]);
            } else if dest.exists() {
                p.failed.push((name, Error::new(Code::BadRequest, "a file with that name already exists")));
            } else {
                self.pull(ask.app.as_deref(), &format!("{}/{name}", ask.path.trim_end_matches('/')), &dest)?;
                p.bytes += bytes;
                p.saved.push(Saved { name, to: dest, bytes });
            }
        }
        Ok(p)
    }
    fn crash_short(&self, ask: &CrashAsk, _: &dyn Fn() -> bool) -> Result<Vec<CrashShort>> {
        let c = CrashShort { file: "Buddy-2026-12-26.ips".into(), app: "Buddy".into(), kind: "crash".into(), exception: "EXC_CRASH SIGABRT".into(), frames: vec!["Buddy+0x10".into()], ..CrashShort::default() };
        Ok(if ["Buddy", "com.example.buddy"].contains(&&*ask.app) { vec![c] } else { Vec::new() })
    }
}

fn in_photos(ask: &FileAsk) -> bool {
    ask.app.is_none() && ask.path.trim_start_matches('/').to_uppercase().starts_with("DCIM")
}

impl Sim {
    /// Names below the folder, and sizes. Of a pattern only `*` at its start is known, and the newest is the last by name.
    fn fitting(&self, ask: &FileAsk) -> Result<Vec<(String, u64)>> {
        let dir = format!("{}/", ask.path.trim_matches('/'));
        let s = self.state();
        let ends = ask.matching.as_ref().map(|m| m.trim_start_matches('*').to_lowercase());
        let mut v: Vec<_> = s.files.iter().filter_map(|(k, d)| Some((k.strip_prefix(&dir)?.to_owned(), d.len() as u64))).filter(|(n, _)| ends.as_ref().is_none_or(|e| n.to_lowercase().ends_with(e))).collect();
        if v.is_empty() {
            return Err(no_file(&ask.path));
        }
        if let Some(n) = ask.newest {
            v.reverse();
            v.truncate(n);
        }
        Ok(v)
    }
}

struct SimLog {
    process: String,
    contains: Option<String>,
    lines: Mutex<Vec<LogLine>>,
}

impl StepLog for SimLog {
    fn step(&self, n: usize) {
        let text = format!("step {n}");
        if self.contains.as_ref().is_none_or(|c| text.contains(c.as_str())) {
            let l = LogLine { step: n, process: self.process.clone(), level: Level::Notice, category: String::new(), text, times: 1 };
            self.lines.lock().unwrap_or_else(|e| e.into_inner()).push(l);
        }
    }
    fn finish(self: Box<Self>) -> StepLines {
        let lines = self.lines.into_inner().unwrap_or_else(|e| e.into_inner());
        StepLines { passed: lines.len(), lines, ..StepLines::default() }
    }
}
