//! Files on the phone.

use super::*;
use phone::{FileAsk, Listing, PullHow, Pulled};

/// `2026-12-27` as seconds since 1970, where the phone is. `time`: the phone's own clock, which ends in its offset.
fn day(s: &str, time: Option<&str>) -> Option<i64> {
    let mut p = s.trim().splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let long = [31, if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let real = (1970..=2100).contains(&y) && (1..=12).contains(&m) && (1..=long[(m - 1) as usize]).contains(&d);
    // `...T09:41:00+05:30`
    let east = time.and_then(|t| {
        let at = t.rfind(['+', '-']).filter(|i| *i > 10)?;
        let (h, min) = t[at + 1..].split_once(':')?;
        let n = h.parse::<i64>().ok()? * 3600 + min.parse::<i64>().ok()? * 60;
        Some(if t[at..].starts_with('-') { -n } else { n })
    });
    real.then(|| seconds([y, m, d, 0, 0, 0]) - seconds([1970, 1, 1, 0, 0, 0]) - east.unwrap_or(0))
}

/// Counts first, then what was asked for.
fn listed(l: Listing) -> serde_json::Value {
    let kinds: serde_json::Map<String, serde_json::Value> = l.kinds.iter().map(|k| (if k.ext.is_empty() { "other".into() } else { k.ext.clone() }, json!(k.count))).collect();
    let files: Vec<_> = l
        .items
        .iter()
        .map(|i| {
            let mut v = json!({ "name": i.name, "size": i.size, "made": i.made.as_ref().or(i.changed.as_ref()) });
            if i.dir {
                v = json!({ "name": i.name, "dir": true });
            }
            if !i.parts.is_empty() {
                v["parts"] = json!(i.parts);
            }
            v
        })
        .collect();
    let note = if l.counts_only {
        Some("Photos are only counted. `newest`, `since` or `match` names some; not every iCloud photo is on the phone".to_owned())
    } else {
        (l.found > files.len()).then(|| format!("{} of {}: narrow it down with `match`, `since` or `newest`, or raise `limit` (at most 200)", files.len(), l.found))
    };
    json!({ "total": l.files, "folders": l.folders, "bytes": l.bytes, "kinds": kinds, "files": files, "note": note })
}

fn pulled(p: Pulled, to: &Path) -> serde_json::Value {
    let why = |e: &Error| e.detail.clone();
    let names: Vec<_> = p.saved.iter().map(|s| s.to.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
    let mut v = json!({ "saved": names, "saved_to": to, "bytes": p.bytes, "complete": p.failed.is_empty() && p.not_done.is_empty() });
    // empty lists only cost tokens
    if !p.same.is_empty() {
        v["there_already"] = json!(p.same);
    }
    if !p.failed.is_empty() {
        v["failed"] = p.failed.iter().map(|(n, e)| json!({ "name": n, "why": why(e) })).collect();
    }
    if !p.not_done.is_empty() {
        v["not_done"] = json!(p.not_done);
        v["note"] = json!(p.ended.as_ref().map(why));
    }
    v
}

impl Core {
    pub(crate) fn files(&self, ask: &Ask, named: Option<&str>, cmd: FilesCmd) -> Result<Answer> {
        let u = self.served(ask, named)?;
        let _busy = Busy::new(&u);
        let (FilesCmd::List { app, .. } | FilesCmd::Pull { app, .. } | FilesCmd::Push { app, .. } | FilesCmd::Delete { app, .. }) = &cmd;
        if let Some(app) = app {
            self.app_refused(ask.client.id, &u, app)?;
        }
        match cmd {
            FilesCmd::List { app, path, newest, since, matching, limit } => {
                let since = match since {
                    Some(s) => {
                        let time = u.facts(Duration::from_secs(600)).ok().and_then(|f| f.time);
                        Some(day(&s, time.as_deref()).ok_or_else(|| Error::new(Code::BadRequest, "`since` is a day such as `2026-12-27`"))?)
                    }
                    None => None,
                };
                let ask = FileAsk { app, path, newest: newest.map(|n| n as usize), since, matching, limit: limit.map(|n| n as usize), ..FileAsk::default() };
                answer(listed(u.usb()?.list(&ask)?))
            }
            FilesCmd::Pull { app, path, to, newest, matching, confirm } if newest.is_some() || matching.is_some() => {
                let to = target(&to)?;
                let which = FileAsk { app, path, newest: newest.map(|n| n as usize), matching, ..FileAsk::default() };
                let mut p = u.usb()?.pull_some(&which, &to, &PullHow::default(), ask.cancelled);
                if let Err(e) = &p
                    && e.code == Code::NotPermitted
                {
                    // it says what they are
                    let what = e.detail.split(". ").next().unwrap_or_default();
                    self.agreed(ask, &u, confirm, "This copies from the user's photos", Deed::new(Act::Other, format!("Copy photos to {}. {what}", to.display())))?;
                    p = u.usb()?.pull_some(&which, &to, &PullHow { confirm, ..PullHow::default() }, ask.cancelled);
                }
                let p = p?;
                answer(pulled(p, &to))
            }
            FilesCmd::Pull { app, path, to, confirm, .. } => {
                let to = target(&to)?;
                if device::is_photo_path(app.as_deref(), &path) {
                    self.agreed(ask, &u, confirm, "This copies from the user's photos", Deed::new(Act::Other, format!("Copy {path} from the photos to {}", to.display())))?;
                }
                let n = u.usb()?.pull(app.as_deref(), &path, &to)?;
                answer(json!({ "saved_to": to, "bytes": n }))
            }
            FilesCmd::Push { app, from, path } => {
                let n = u.usb()?.push(app.as_deref(), &source(&from)?, &path, &|| self.ends_now(ask, &u)).map_err(|e| self.blame_hold(&u, e))?;
                let photos = app.is_none() && Path::new(&path).components().any(|c| c.as_os_str().eq_ignore_ascii_case("DCIM"));
                answer(json!({ "copied_to": path, "bytes": n, "note": photos.then_some("The file was copied. It may not show up in Photos") }))
            }
            FilesCmd::Delete { app, path, confirm } => {
                let of = app.as_deref().map(|a| format!(" of {a}")).unwrap_or_default();
                self.agreed(ask, &u, confirm, "Deleting a file on the phone can't be undone", Deed { to: Some(format!("{path}{of}")), ..Deed::new(Act::Delete, format!("Delete the file {path}{of} for good")) })?;
                self.may_change(&u)?;
                u.usb()?.delete(app.as_deref(), &path)?;
                answer(json!({ "deleted": path }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_begin_where_the_phone_is() {
        assert_eq!(day("1970-01-02", None), Some(86_400));
        assert_eq!(day("2026-12-27", Some("2026-12-27T09:41:00Z")), Some(1_798_329_600));
        assert_eq!(day("2026-12-27", Some("2026-12-27T09:41:00+05:30")), Some(1_798_329_600 - 19_800));
        assert_eq!(day("2026-12-27", Some("2026-12-27T09:41:00-08:00")), Some(1_798_329_600 + 28_800));
        assert!(day("2028-02-29", None).is_some());
        for bad in ["", "2026", "27.12.2026", "2026-13-01", "2026-02-29", "2026-04-31", "2026-1-0", "0-1-1", "2026-12-27T10:00", "yesterday"] {
            assert_eq!(day(bad, None), None, "{bad}");
        }
    }
}
