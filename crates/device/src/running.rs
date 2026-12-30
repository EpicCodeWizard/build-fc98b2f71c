//! Which apps have a process, and how much room they take.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use phone::{AppSize, AppSizes, OneApp, Running, RunningApp};
use plist::{Dictionary, Value};
use proto::{AppInfo, Result};

use crate::error::*;
use crate::link::{limit, run, socket};
use crate::trace::{processes, Process};
use crate::{app, int, text, wire, Phone};

/// Names in the phone's list of processes may be cut from here on. Not established, so a cut name is only a "maybe".
const CUT: usize = 15;
/// Apps per question: the phone adds up one after the other before it answers.
const GROUP: usize = 6;

pub(crate) struct Installed {
    pub info: AppInfo,
    /// What its process is called.
    pub executable: String,
}

/// How a process's name fits an executable's.
#[derive(PartialEq)]
enum Fit {
    Yes,
    Maybe,
    No,
}

fn fit(process: &str, executable: &str) -> Fit {
    if process == executable {
        Fit::Yes
    } else if process.chars().count() >= CUT && executable.starts_with(process) {
        Fit::Maybe
    } else {
        Fit::No
    }
}

pub(crate) fn judge(bundle_id: &str, apps: &[Installed], all: &[Process]) -> Result<Running> {
    let me = apps.iter().find(|a| a.info.bundle_id == bundle_id).ok_or_else(|| bad(format!("There is no app with exactly this bundle ID on the iPhone. {EXACT}")))?;
    if me.executable.is_empty() {
        return Ok(Running::Unsure("the iPhone does not say what this app's process is called"));
    }
    let sure: Vec<u32> = all.iter().filter(|p| fit(&p.name, &me.executable) == Fit::Yes).map(|p| p.pid).collect();
    let twin = apps.iter().any(|a| a.info.bundle_id != bundle_id && a.executable == me.executable);
    Ok(match sure.is_empty() {
        true if all.iter().any(|p| fit(&p.name, &me.executable) == Fit::Maybe) => Running::Unsure("a process runs whose name is cut off and could be this app's"),
        // no process of that name: neither this app nor its twin
        true => Running::No,
        false if twin => Running::Unsure("another installed app's process has the same name"),
        false => Running::Yes(sure),
    })
}

pub(crate) fn runners(apps: Vec<Installed>, all: &[Process]) -> Vec<RunningApp> {
    let mut names: HashMap<String, usize> = HashMap::new();
    apps.iter().for_each(|a| *names.entry(a.executable.clone()).or_default() += 1);
    let one = |a: Installed| {
        let pids: Vec<u32> = all.iter().filter(|p| !a.executable.is_empty() && p.name == a.executable).map(|p| p.pid).collect();
        let shared_name = names[&a.executable] > 1;
        (!pids.is_empty()).then_some(RunningApp { bundle_id: a.info.bundle_id, name: a.info.name, pids, shared_name })
    };
    apps.into_iter().filter_map(one).collect()
}

fn strings(v: impl IntoIterator<Item = impl Into<String>>) -> Value {
    Value::Array(v.into_iter().map(|s| Value::String(s.into())).collect())
}

impl Phone {
    /// Hidden ones are left out, as everywhere.
    async fn installed(&self) -> Result<Vec<Installed>> {
        let v = self.browse(true, &[]).await?;
        Ok(v.iter().filter_map(|v| Some(Installed { info: app(v)?, executable: text(v.as_dictionary()?, "CFBundleExecutable").unwrap_or_default() })).collect())
    }

    pub(crate) async fn is_running(&self, bundle_id: &str) -> Result<Running> {
        let apps = self.installed().await?;
        let all = self.link.again(async || processes(&self.link).await).await?;
        judge(bundle_id, &apps, &all)
    }

    pub(crate) async fn all_running(&self) -> Result<Vec<RunningApp>> {
        let apps = self.installed().await?;
        let all = self.link.again(async || processes(&self.link).await).await?;
        Ok(runners(apps, &all))
    }

    pub(crate) async fn sizes(&self, most: Duration) -> Result<AppSizes> {
        let end = Instant::now() + most;
        let apps: Vec<AppInfo> = self.browse(true, &[]).await?.iter().filter_map(app).collect();
        let mut out = AppSizes::default();
        for (i, g) in apps.chunks(GROUP).enumerate() {
            let left = end.saturating_duration_since(Instant::now());
            let ids: Vec<&str> = g.iter().map(|a| &*a.bundle_id).collect();
            let r = match left.is_zero() {
                true => Err(timed_out()),
                false => limit(left, self.sizes_of(&ids)).await,
            };
            match r {
                Ok(d) => out.apps.extend(g.iter().filter_map(|a| size(a, d.get(&a.bundle_id)?.as_dictionary()?))),
                // what is there is worth more than an error, unless there is nothing
                Err(e) if out.apps.is_empty() && Instant::now() < end => return Err(e.error()),
                Err(_) => {
                    out.not_asked = apps.len() - i * GROUP;
                    break;
                }
            }
        }
        out.apps.sort_by_key(|a| std::cmp::Reverse(a.app_bytes + a.data_bytes.unwrap_or(0)));
        Ok(out)
    }

    pub(crate) fn look_up_one(&self, bundle_id: &str) -> Result<Option<OneApp>> {
        if !crate::front::is_bundle_id(bundle_id) {
            return Err(bad("That is not a bundle ID."));
        }
        let want = ["CFBundleIdentifier", "CFBundleShortVersionString", "CFBundleVersion", "UIFileSharingEnabled", "CFBundleDisplayName", "ApplicationType", "SBAppTags", "StaticDiskUsage", "DynamicDiskUsage"];
        let mut all = run(self.link.again(async || limit(Duration::from_secs(30), self.look_up(&[bundle_id], &want)).await))?;
        let Some(v) = all.remove(bundle_id) else { return Ok(None) };
        let d = v.as_dictionary().ok_or_else(|| garbled().error())?;
        let info = match app(&v) {
            Some(a) if a.bundle_id == bundle_id => a,
            // hidden, as everywhere
            None if text(d, "CFBundleIdentifier").as_deref() == Some(bundle_id) => return Ok(None),
            _ => return Err(garbled().error()),
        };
        Ok(Some(OneApp { info, app_bytes: int(d, "StaticDiskUsage"), data_bytes: int(d, "DynamicDiskUsage") }))
    }

    async fn sizes_of(&self, ids: &[&str]) -> std::result::Result<Dictionary, Fail> {
        self.look_up(ids, &["CFBundleIdentifier", "StaticDiskUsage", "DynamicDiskUsage"]).await
    }

    async fn look_up(&self, ids: &[&str], want: &[&str]) -> std::result::Result<Dictionary, Fail> {
        let mut s = socket(self.link.service("com.apple.mobile.installation_proxy").await?)?;
        let mut o = Dictionary::new();
        o.insert("BundleIDs".into(), strings(ids.iter().copied()));
        o.insert("ReturnAttributes".into(), strings(want.iter().copied()));
        let mut q = Dictionary::new();
        q.insert("Command".into(), "Lookup".into());
        q.insert("ClientOptions".into(), Value::Dictionary(o));
        wire::write(&mut s, &wire::frame(&q)?).await?;
        let mut r = wire::read_dict(&mut s).await?;
        match r.remove("LookupResult").and_then(Value::into_dictionary) {
            Some(d) => Ok(d),
            None => Err(refused("This iPhone does not answer about single apps.").into()),
        }
    }
}

fn size(a: &AppInfo, d: &Dictionary) -> Option<AppSize> {
    let app_bytes = int(d, "StaticDiskUsage")?;
    Some(AppSize { bundle_id: a.bundle_id.clone(), name: a.name.clone(), app_bytes, data_bytes: int(d, "DynamicDiskUsage") })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<Installed> {
        let one = |id: &str, exe: &str| Installed { info: AppInfo { bundle_id: id.into(), name: id.into(), version: String::new(), system: false, file_sharing: false, executable: exe.into() }, executable: exe.into() };
        vec![one("a.probe", "InputProbe"), one("b.flutter", "Runner"), one("c.flutter", "Runner"), one("d.long", "AVeryLongExecutableName"), one("e.none", "")]
    }

    fn of(names: &[&str]) -> Vec<Process> {
        names.iter().enumerate().map(|(i, n)| Process { pid: i as u32 + 10, name: n.to_string() }).collect()
    }

    #[test]
    fn running_or_not_or_not_sure() {
        let is = |id: &str, all: &[&str]| judge(id, &apps(), &of(all)).unwrap();
        assert_eq!(is("a.probe", &["launchd", "InputProbe", "InputProbe"]), Running::Yes(vec![11, 12]));
        assert_eq!(is("a.probe", &["launchd", "InputProbeExtension", "inputprobe"]), Running::No);
        assert!(matches!(is("b.flutter", &["Runner"]), Running::Unsure(_)));
        assert_eq!(is("b.flutter", &["launchd"]), Running::No);
        assert!(matches!(is("d.long", &["AVeryLongExecut"]), Running::Unsure(_)));
        assert_eq!(is("d.long", &["AVery"]), Running::No);
        assert!(matches!(is("e.none", &["launchd"]), Running::Unsure(_)));
        assert!(judge("not.there", &apps(), &of(&["launchd"])).is_err());
        let v = runners(apps(), &of(&["Runner", "InputProbe"]));
        assert_eq!(v.iter().map(|r| (&*r.bundle_id, r.shared_name)).collect::<Vec<_>>(), [("a.probe", false), ("b.flutter", true), ("c.flutter", true)]);
    }
}
