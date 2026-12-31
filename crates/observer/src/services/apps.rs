//! Listing, installing and removing apps, and waiting for one.

use super::*;
use phone::{AppSize, AppSizes, Place};

/// Adding up what every app stores takes a full phone long.
const SIZES: Duration = Duration::from_secs(45);
/// Between two looks for an app that is being installed.
const LOOK: Duration = Duration::from_secs(3);

fn place(p: Option<&Place>) -> String {
    match p {
        Some(Place::Dock) => "dock".into(),
        Some(Place::Page(n)) => format!("page {n}"),
        Some(Place::Folder(Some(n), name)) => format!("page {n}, folder {name}"),
        Some(Place::Folder(None, name)) => format!("dock, folder {name}"),
        // it may be in the App Library, or hidden: which one is the user's business
        None => "not on the Home Screen".into(),
    }
}

/// The app that is meant, by its bundle id or its whole name.
fn find<'a>(all: &'a [AppInfo], app: &str) -> Result<Option<&'a AppInfo>> {
    let app = app.trim();
    if let Some(a) = all.iter().find(|a| a.bundle_id.eq_ignore_ascii_case(app)) {
        return Ok(Some(a));
    }
    let hits: Vec<_> = all.iter().filter(|a| a.name.to_lowercase() == app.to_lowercase()).collect();
    match hits[..] {
        [] => Ok(None),
        [a] => Ok(Some(a)),
        _ => Err(Error::new(Code::BadRequest, "More than one app has that name: use the bundle ID").closest(hits.iter().map(|a| a.bundle_id.clone()).collect())),
    }
}

/// Surely a bundle id: `com.example.app`. `Booking.com` and `F.A.C.T` are names.
fn is_id(s: &str) -> bool {
    let mut parts = s.split('.');
    parts.next().is_some_and(|p| p.len() >= 2) && s.split('.').count() >= 3 && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
}

impl Unit {
    /// Whether it is there now. Only a name needs the list of all apps.
    fn look_for(&self, app: &str) -> Result<Option<AppInfo>> {
        if is_id(app) {
            return Ok(self.usb()?.one_app(app)?.map(|a| a.info));
        }
        self.forget_apps();
        Ok(find(&self.apps()?, app)?.cloned())
    }
}

impl Core {
    pub(crate) fn apps(self: &Arc<Self>, ask: &Ask, named: Option<&str>, cmd: AppsCmd) -> Result<Answer> {
        let u = self.served(ask, named)?;
        match cmd {
            AppsCmd::List { system, query, running, sizes, place: places, limit } => {
                if places && query.as_ref().is_none_or(|q| q.trim().is_empty()) {
                    // names of folders are the user's own words: only the ones that matter
                    return Err(Error::new(Code::BadRequest, "`where` needs `query`: name the app that is looked for"));
                }
                // the exact id of an app that is there: that one, and nobody reads the others
                let id = query.as_ref().map(|q| q.trim()).filter(|q| is_id(q));
                let alone = match id {
                    Some(id) => u.usb()?.one_app(id)?,
                    None => None,
                };
                let q = query.map(|q| q.to_lowercase());
                let hit = |a: &AppInfo| (system || !a.system) && q.as_ref().is_none_or(|q| a.name.to_lowercase().contains(q) || a.bundle_id.to_lowercase().contains(q));
                let mut v: Vec<AppInfo> = match &alone {
                    Some(a) => vec![a.info.clone()],
                    None => u.apps()?.into_iter().filter(hit).collect(),
                };
                let (usb, mut notes) = (u.usb()?, Vec::new());
                let runs = if running { usb.running_apps()? } else { Vec::new() };
                if running {
                    v.retain(|a| runs.iter().any(|r| r.bundle_id == a.bundle_id));
                    if v.iter().any(|a| runs.iter().any(|r| r.bundle_id == a.bundle_id && r.shared_name)) {
                        notes.push("`running: \"not sure\"`: another app's process has the same name".to_owned());
                    }
                }
                let big = match &alone {
                    _ if !sizes => AppSizes::default(),
                    Some(a) => {
                        let one = |app_bytes| AppSize { bundle_id: a.info.bundle_id.clone(), name: a.info.name.clone(), app_bytes, data_bytes: a.data_bytes };
                        AppSizes { apps: a.app_bytes.map(one).into_iter().collect(), not_asked: 0 }
                    }
                    None => usb.app_sizes(SIZES)?,
                };
                if sizes {
                    let size = |a: &AppInfo| big.apps.iter().find(|s| s.bundle_id == a.bundle_id).map(|s| s.app_bytes + s.data_bytes.unwrap_or(0));
                    v.sort_by_key(|a| std::cmp::Reverse(size(a)));
                    if big.not_asked > 0 {
                        notes.push(format!("There was no time for the sizes of {} apps", big.not_asked));
                    }
                }
                let at = if places { usb.places()? } else { Vec::new() };
                let total = v.len();
                v.truncate(limit.map_or(total, |n| n.max(1) as usize));
                if v.len() < total {
                    notes.push(format!("{} of {total}", v.len()));
                }
                let one = |a: AppInfo| {
                    let mut j = json!({ "bundle_id": a.bundle_id, "name": a.name, "version": a.version, "system": a.system, "file_sharing": a.file_sharing });
                    if running {
                        let sure = runs.iter().any(|r| r.bundle_id == a.bundle_id && !r.shared_name);
                        j["running"] = if sure { json!(true) } else { json!("not sure") };
                    }
                    if let Some(s) = big.apps.iter().find(|s| s.bundle_id == a.bundle_id) {
                        (j["app_bytes"], j["data_bytes"]) = (json!(s.app_bytes), json!(s.data_bytes));
                    }
                    if self.cfg.blocked.holds(&a.bundle_id, &a.name) {
                        j["blocked"] = json!(true);
                    }
                    if places {
                        j["where"] = json!(place(at.iter().find(|p| p.0 == a.bundle_id).map(|p| &p.1)));
                    }
                    j
                };
                let apps: Vec<_> = v.into_iter().map(one).collect();
                answer(if notes.is_empty() { json!({ "apps": apps }) } else { json!({ "apps": apps, "note": notes.join(". ") }) })
            }
            AppsCmd::Wait { app, seconds } => {
                let app = app.trim();
                if app.is_empty() {
                    return Err(Error::new(Code::BadRequest, "Name the app that is being installed"));
                }
                let end = Instant::now() + Duration::from_secs(seconds.unwrap_or(45).clamp(1, 110).into());
                let mut first = true;
                loop {
                    match u.look_for(app) {
                        Ok(Some(a)) => {
                            // a list from before doesn't have it
                            u.forget_apps();
                            return answer(json!({ "installed": true, "bundle_id": a.bundle_id, "name": a.name, "version": a.version, "note": first.then_some("It was there already. That doesn't tell whether an update is done") }));
                        }
                        Ok(None) => {}
                        // a connection may drop while the user is at the phone
                        Err(e) if e.retryable && Instant::now() < end => {}
                        Err(e) => return Err(e),
                    }
                    first = false;
                    let next = end.min(Instant::now() + LOOK);
                    while Instant::now() < next && !(ask.cancelled)() {
                        std::thread::sleep(next.saturating_duration_since(Instant::now()).min(Duration::from_millis(50)));
                    }
                    if (ask.cancelled)() {
                        return Err(Error::new(Code::Cancelled, "Cancelled"));
                    }
                    if Instant::now() >= end {
                        let exact = if is_id(app) { ". That was taken for a bundle ID, which has to be exact, capitals too. Signing can put something in front of it for an app that isn't from the App Store: `list` with it as `query` finds that" } else { "" };
                        return Err(Error::new(Code::WaitTimeout, format!("It is not installed yet. Ask again, or look at the phone: the App Store may wait for the user{exact}")));
                    }
                }
            }
            AppsCmd::Install { path, confirm } => {
                let ipa = source(&path)?;
                self.agreed(ask, &u, confirm, "This installs an app on the phone, or replaces the one that is there", Deed::new(Act::Allow, format!("Install the app {}", ipa.display())))?;
                let what = format!("Installing {}", ipa.file_name().unwrap_or_default().to_string_lossy());
                let core = self.clone();
                self.jobs.run(ask, what, move |tell| {
                    let _busy = Busy::new(&u);
                    core.may_change(&u)?;
                    // it goes on without its client, but not against the user's word
                    u.usb()?.install(&ipa, &|p| tell(p as f64), &|| core.may_change(&u).is_err()).map_err(|e| core.blame_hold(&u, e))?;
                    u.forget_apps();
                    Ok(json!({ "installed": true }))
                })
            }
            AppsCmd::Ask { app, reason } => self.ask_app(ask, &u, &app, &reason),
            AppsCmd::Note { app, text } => self.leave_note(ask, &u, &app, &text),
            AppsCmd::Uninstall { bundle_id, confirm } => {
                self.app_refused(ask.client.id, &u, &bundle_id)?;
                self.agreed(ask, &u, confirm, "Uninstalling deletes the app and its data", Deed { to: Some(bundle_id.clone()), ..Deed::new(Act::Delete, format!("Uninstall the app {bundle_id} and delete its data")) })?;
                self.may_change(&u)?;
                u.usb()?.uninstall(&bundle_id)?;
                u.forget_apps();
                answer(json!({ "uninstalled": bundle_id }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_dots_are_no_ids() {
        assert!(["com.example.buddy", "com.apple.mobilenotes", "org.x-y.my_app", "com.iphonemcp.inputprobe"].iter().all(|s| is_id(s)));
        assert!(!["Booking.com", "F.A.C.T", "Notes", "", "com.example", "com..x", "Mr. T. Bird", "com.example.caf\u{e9}"].iter().any(|s| is_id(s)));
    }
}
