//! Notifications that the phone shares. Only what is of an app that the agent named is read.

use phone::{Cleared, Pressed, Stopped};

use super::*;

fn name_it() -> Error {
    Error::new(Code::BadRequest, "Name the app with `app`: only notifications of a named app are read. `list` without `app` shows which apps have some")
}

fn has(n: &Notification, contains: Option<&String>) -> bool {
    contains.is_none_or(|c| {
        let c = c.to_lowercase();
        [&n.title, &n.subtitle, &n.message].iter().any(|t| t.to_lowercase().contains(&c))
    })
}

fn cleared(app: &str, c: Cleared) -> serde_json::Value {
    let why = c.stopped.map(|s| match s {
        Stopped::Cancelled => "It was cancelled",
        Stopped::Call => "It stopped, as a call is coming in",
        Stopped::Lost => "It stopped, as the connection ended",
        Stopped::NotConfirmed => "It stopped: the button was pressed, but the phone didn't say that the notification is gone. Look before you do it again",
        Stopped::Enough => "That is as many as go at once",
    });
    json!({ "app": app, "cleared": c.cleared, "vanished": c.vanished, "refused": c.refused, "not_confirmed": c.not_confirmed, "left": c.left, "note": why })
}

impl Core {
    pub(crate) fn notifications(&self, ask: &Ask, named: Option<&str>, cmd: NotificationsCmd) -> Result<Answer> {
        let u = self.choose(ask.client.id, named)?;
        let inbox = u.inbox()?;
        if inbox.state() == Tri::Off {
            let what = format!("On the iPhone, open Settings > Bluetooth, tap the (i) next to \"{}\" and turn on Share System Notifications", self.host.pc_name());
            let e = "The phone does not share its notifications with this PC, so there are none here, no one-time codes and no warning of a call. Everything else works";
            return Err(Error::new(Code::NotificationsOff, e).user(what));
        }
        let secs = |s: Option<u32>| Duration::from_secs(s.unwrap_or(30).clamp(1, 110).into());
        // taking the phone back ends a clearing half way too
        let stop = || (ask.cancelled)() || self.paused.load(Relaxed);
        match cmd {
            NotificationsCmd::List { app: None, contains: Some(_), .. } => Err(name_it()),
            NotificationsCmd::List { app: None, .. } => {
                let o = inbox.overview()?;
                let apps: Vec<_> = o.apps.iter().map(|a| json!({ "app": a.app, "app_id": a.app_id, "count": a.count })).collect();
                answer(json!({ "apps": apps, "complete": o.complete }))
            }
            NotificationsCmd::List { app: Some(app), contains, limit } => {
                let r = inbox.read(&app, ask.cancelled)?;
                if r.notifications.is_empty() && r.unread == 0 {
                    let there: Vec<String> = inbox.overview()?.apps.into_iter().map(|a| a.app).collect();
                    return answer(json!({ "notifications": [], "note": "That app has none now, if the name is right. It has to be the exact name or the bundle ID", "apps_with_some": there }));
                }
                let mut v: Vec<_> = r.notifications.into_iter().filter(|n| has(n, contains.as_ref())).collect();
                let all = v.len();
                v.truncate(limit.unwrap_or(20).min(200) as usize);
                answer(json!({ "notifications": v, "more": all - v.len(), "unread": r.unread }))
            }
            NotificationsCmd::Wait { app, contains, seconds } => {
                let n = inbox.next(&app.ok_or_else(name_it)?, &|n| has(n, contains.as_ref()), secs(seconds), ask.cancelled)?;
                answer(json!({ "notification": n }))
            }
            NotificationsCmd::Clear { app, label, confirm } => {
                let label = match label {
                    Some(l) if confirm => l,
                    l => {
                        let c = inbox.clearing(&app, ask.cancelled)?;
                        let labels: Vec<_> = c.labels.iter().filter(|x| l.as_ref().is_none_or(|l| *l == x.0)).map(|(l, n)| json!({ "label": l, "count": n })).collect();
                        let note = "Nothing was pressed. Ask the user, then call again with the `label` and `confirm: true`. It can't be undone";
                        return answer(json!({ "app": c.app, "labels": labels, "without_such_a_button": c.without, "note": note }));
                    }
                };
                if self.paused.load(Relaxed) {
                    return Err(paused());
                }
                answer(cleared(&app, inbox.clear(&app, &label, true, &stop)?))
            }
            NotificationsCmd::Perform { id, label, confirm } => {
                if confirm && self.paused.load(Relaxed) {
                    return Err(paused());
                }
                let gone = inbox.press(id, &label, confirm)? == Pressed::Gone;
                answer(json!({ "performed": label, "gone": gone }))
            }
            NotificationsCmd::Code { app, any_age: true, .. } => {
                let app = app.ok_or_else(name_it)?;
                let code = |n: &Notification| self.host.one_time_code(&n.title, &format!("{} {}", n.subtitle, n.message));
                let all = inbox.read(&app, ask.cancelled)?.notifications;
                let (n, code) = all.iter().find_map(|n| Some((n, code(n)?))).ok_or_else(|| Error::new(Code::WaitTimeout, "No notification of that app on the phone holds a one-time code"))?;
                answer(json!({ "code": code, "app": n.app, "date": n.date }))
            }
            NotificationsCmd::Code { app, seconds, .. } => {
                let c = inbox.code(&app.ok_or_else(name_it)?, secs(seconds), ask.cancelled).map_err(|e| match e.code {
                    Code::WaitTimeout => Error { detail: format!("{}. For one that is older than 5 minutes, and still on the phone: `any_age: true`", e.detail), ..e },
                    _ => e,
                })?;
                answer(json!({ "code": c.code, "app": c.app, "age_seconds": c.age.as_secs() }))
            }
        }
    }
}
