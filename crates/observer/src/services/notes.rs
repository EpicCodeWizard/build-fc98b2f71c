//! Notifications that the phone shares. Only what is of an app that the agent named is read.

use phone::{Cleared, Pressed, Stopped};

use super::*;
use crate::memory::Named;

const UNSEEN: &str = "A one-time code is there. `type` with `code_from` types it without you seeing it. Only if the task needs the digits: `device` do `code` with [\"digits\"], which asks the user";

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
        if let NotificationsCmd::List { app: Some(app), .. } | NotificationsCmd::Wait { app: Some(app), .. } | NotificationsCmd::Code { app: Some(app), .. } | NotificationsCmd::Clear { app, .. } = &cmd {
            self.app_refused(ask.client.id, &u, app)?;
        }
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
                for n in &r.notifications {
                    self.sent_refused(ask.client.id, &u, &n.app_id, &n.app)?;
                }
                let mut v = r.notifications;
                // before the filter, which could else be used to guess the digits
                v.iter_mut().for_each(|n| self.hide_code(n));
                v.retain(|n| has(n, contains.as_ref()));
                let all = v.len();
                v.truncate(limit.unwrap_or(20).min(200) as usize);
                answer(json!({ "notifications": v, "more": all - v.len(), "unread": r.unread }))
            }
            NotificationsCmd::Wait { app, contains, seconds } => {
                let pass = |n: &Notification| {
                    let mut n = n.clone();
                    self.hide_code(&mut n);
                    has(&n, contains.as_ref())
                };
                let mut n = inbox.next(&app.ok_or_else(name_it)?, &pass, secs(seconds), ask.cancelled)?;
                self.sent_refused(ask.client.id, &u, &n.app_id, &n.app)?;
                self.hide_code(&mut n);
                answer(json!({ "notification": n }))
            }
            NotificationsCmd::Clear { app, label, confirm } => {
                let app = app.trim().to_owned();
                // the yes is for what the user was asked about: used once, and nothing that came or changed since
                let same = |n: &Named| n.udid == u.udid && n.app.eq_ignore_ascii_case(&app);
                let named = label.as_ref().filter(|_| confirm).and_then(|_| self.memory(ask.client.id, |m| m.clearing.take_if(|n| same(n))));
                let (Some(label), Some(named)) = (&label, named) else {
                    let c = inbox.clearing(&app, ask.cancelled)?;
                    self.app_refused(ask.client.id, &u, &c.app)?;
                    let labels: Vec<_> = c.labels.into_iter().filter(|x| label.as_ref().is_none_or(|l| *l == x.0)).collect();
                    let shown: Vec<_> = labels.iter().map(|(l, ids)| json!({ "label": l, "count": ids.len() })).collect();
                    self.memory(ask.client.id, |m| m.clearing = Some(Named { udid: u.udid.clone(), app: app.clone(), labels }));
                    let note = "Nothing was pressed. Ask the user about exactly these, then call again with the `label` and `confirm: true`. It can't be undone";
                    return answer(json!({ "app": c.app, "labels": shown, "without_such_a_button": c.without, "note": note }));
                };
                let Some((_, ids)) = named.labels.iter().find(|l| l.0 == *label) else {
                    let e = Error::new(Code::BadRequest, "None of the notifications you were shown can be cleared with a button of exactly that label");
                    return Err(e.closest(named.labels.into_iter().map(|l| l.0).collect()));
                };
                if self.paused.load(Relaxed) {
                    return Err(paused());
                }
                let deed = Deed { app: Some(app.clone()), ..Deed::new(Act::Delete, format!("Press '{label}' on {} notifications of {app}. It can't be undone", ids.len())) };
                if let Err(e) = self.agreed(ask, &u, true, "", deed) {
                    // the call that comes back after the user's yes is about the same ones
                    if e.code == Code::NeedsApproval {
                        self.memory(ask.client.id, |m| m.clearing = Some(named));
                    }
                    return Err(e);
                }
                answer(cleared(&app, inbox.clear(&app, label, ids, true, &stop)?))
            }
            NotificationsCmd::Perform { id, label, confirm } => {
                if confirm && self.paused.load(Relaxed) {
                    return Err(paused());
                }
                if let Some(n) = inbox.known(id) {
                    self.sent_refused(ask.client.id, &u, &n.app_id, &n.app)?;
                }
                if confirm {
                    if let Err(e) = inbox.press(id, &label, false)
                        && e.code != Code::NotPermitted
                    {
                        return Err(e);
                    }
                    let n = inbox.known(id);
                    let of = |f: fn(&Notification) -> &String| n.as_ref().map(|n| f(n).clone()).filter(|s| !s.is_empty());
                    let deed = Deed { to: of(|n| &n.title), text: of(|n| &n.message), app: of(|n| &n.app), ..Deed::new(Act::Other, format!("Press '{label}' on this notification")) };
                    self.agreed(ask, &u, true, "", deed)?;
                }
                let gone = inbox.press(id, &label, confirm)? == Pressed::Gone;
                answer(json!({ "performed": label, "gone": gone }))
            }
            NotificationsCmd::Code { app, any_age: true, digits, .. } => {
                let app = app.ok_or_else(name_it)?;
                let code = |n: &Notification| self.host.one_time_code(&n.title, &format!("{} {}", n.subtitle, n.message));
                let all = inbox.read(&app, ask.cancelled)?.notifications;
                let (n, code) = all.iter().find_map(|n| Some((n, code(n)?))).ok_or_else(|| Error::new(Code::WaitTimeout, "No notification of that app on the phone holds a one-time code"))?;
                self.sent_refused(ask.client.id, &u, &n.app_id, &n.app)?;
                if !digits {
                    return answer(json!({ "app": n.app, "date": n.date, "note": UNSEEN }));
                }
                self.may_tell_code(ask, &u, &n.app, &code)?;
                answer(json!({ "code": code, "app": n.app, "date": n.date }))
            }
            NotificationsCmd::Code { app, seconds, digits, .. } => {
                let c = inbox.code(&app.ok_or_else(name_it)?, secs(seconds), ask.cancelled).map_err(|e| match e.code {
                    Code::WaitTimeout => Error { detail: format!("{}. For one that is older than 5 minutes, and still on the phone: `any_age: true`", e.detail), ..e },
                    _ => e,
                })?;
                self.sent_refused(ask.client.id, &u, &c.app_id, &c.app)?;
                if !digits {
                    return answer(json!({ "app": c.app, "age_seconds": c.age.as_secs(), "note": UNSEEN }));
                }
                self.may_tell_code(ask, &u, &c.app, &c.code)?;
                answer(json!({ "code": c.code, "app": c.app, "age_seconds": c.age.as_secs() }))
            }
        }
    }
}
