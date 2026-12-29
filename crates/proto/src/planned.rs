//! What can be asked for already and does nothing yet. It is refused before anything is sent. Whoever builds a part takes
//! its line out here, and sets `built` in [`crate::item::ACTIONS`] for an action.

use crate::wire::Call;
use crate::*;

/// The first of these that is there.
fn first(v: &[(bool, &'static str)]) -> Option<&'static str> {
    v.iter().find(|p| p.0).map(|p| p.1)
}

impl Action {
    pub fn planned(&self) -> Option<&'static str> {
        let part = match &self.what {
            Do::Tap { count, .. } => first(&[(count.is_some(), "`count`")]),
            Do::Drag { via, lift, after_tap, .. } => first(&[(!via.is_empty(), "`via`"), (*lift, "`lift`"), (*after_tap, "`after_tap`")]),
            Do::WaitFor { app, .. } => first(&[(app.is_some(), "`app`")]),
            Do::Assert { app, same_as, ignore, most, .. } => first(&[(app.is_some(), "`app`"), (same_as.is_some(), "`same_as`"), (!ignore.is_empty(), "`ignore`"), (most.is_some(), "`most`")]),
            Do::Screenshot { save_to } => first(&[(save_to.is_some(), "`save_to`")]),
            Do::Read { save_to, .. } => first(&[(save_to.is_some(), "`save_to`")]),
            Do::Reveal { .. } => Some("`reveal`"),
            Do::Choose { .. } => Some("`choose`"),
            Do::Pick { .. } => Some("`pick`"),
            Do::SetSlider { .. } => Some("`set_slider`"),
            Do::Run { .. } => Some("`run`"),
            Do::Pause => Some("`pause`"),
            Do::DoubleTap { .. } | Do::LongPress { .. } | Do::Press { .. } | Do::Move { .. } | Do::Release | Do::Swipe { .. } | Do::Scroll { .. } | Do::ScrollTo { .. } | Do::ScrollEnd { .. } | Do::Go { .. } | Do::Back { .. } => None,
            Do::Type { .. } | Do::SetSwitch { .. } | Do::Answer { .. } => None,
            Do::Key { .. } | Do::Home | Do::Spotlight | Do::AppSwitcher | Do::OpenApp { .. } | Do::CloseApp { .. } | Do::OpenUrl { .. } | Do::SystemMenu { .. } | Do::Wait { .. } | Do::Zoom { .. } | Do::Keyboard { .. } | Do::Skip => None,
        };
        part.or_else(|| {
            let far = |c: &Option<Condition>| c.as_ref().is_some_and(Condition::is_planned);
            first(&[(far(&self.only_if), "`if` with `app`"), (far(&self.expect), "`expect` with `app`"), (far(&self.until), "`until` with `app`")])
        })
    }
}

impl Call {
    /// What of this call isn't built.
    pub fn planned(&self) -> Option<String> {
        let one = |v: &[(bool, &'static str)]| first(v).map(str::to_owned);
        match self {
            Call::Batch(a) => {
                let view = matches!(a.observe, Some(Observe::Small | Observe::Changes));
                let all = [(a.log.is_some(), "`log`"), (a.record_to.is_some(), "`record_to`"), (view, "This view"), (a.region.is_some(), "`region`")];
                one(&all).or_else(|| a.actions.iter().enumerate().find_map(|(i, a)| Some(format!("Action {i}: {}", a.planned()?))))
            }
            Call::Phones(a) => one(&[(matches!(a.default_view, Some(Observe::Small | Observe::Changes)), "This view")]),
            Call::Screen(a) => one(&[(a.detail == Some(Detail::Small), "`small`"), (a.save_to.is_some(), "`save_to`")]),
            Call::Record { cmd: RecordCmd::Start { seconds, frames, .. }, .. } => one(&[(seconds.is_some(), "`seconds`"), (frames.is_some(), "`frames`")]),
            Call::Media { .. } => Some("`media`".into()),
            Call::Scripts { .. } => Some("Saving scripts".into()),
            Call::Apps { .. } | Call::Device { .. } | Call::Logs { .. } | Call::Files { .. } | Call::Record { .. } | Call::Notifications { .. } | Call::Setup(_) | Call::Diagnose { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{self, ACTIONS};
    use serde_json::json;

    #[test]
    fn the_table_of_actions_says_the_same() {
        let all = json!({ "text": "a", "name": "a", "path": ["a"], "side": "left", "item": "a", "value": "a", "on": true, "share": 1 });
        for u in ACTIONS.iter().filter(|u| !u.built && !u.area.is_empty()) {
            let mut v = json!({ "do": u.name });
            for (k, x) in all.as_object().unwrap() {
                let wanted = u.needs.contains(&&**k) || k == "text" && u.needs.contains(&"target") || matches!((u.name, &**k), ("choose", "item") | ("pick", "value"));
                if wanted {
                    v[k] = x.clone();
                }
            }
            let a = item::action(v).unwrap_or_else(|e| panic!("{}: {}", u.name, e.detail));
            assert_eq!(a.planned(), Some(&*format!("`{}`", u.name)));
        }
    }

    #[test]
    fn a_field_that_does_nothing_yet_is_named_with_its_step() {
        let batch = |v: serde_json::Value| Call::Batch(serde_json::from_value(v).unwrap());
        let c = batch(json!({ "actions": [{ "do": "home" }, { "do": "tap", "text": "a", "expect": { "app": "b" } }] }));
        assert_eq!(c.planned().as_deref(), Some("Action 1: `expect` with `app`"));
        assert_eq!(batch(json!({ "actions": [{ "do": "home" }], "record_to": "a" })).planned().as_deref(), Some("`record_to`"));
        assert_eq!(batch(json!({ "actions": [{ "do": "assert", "not_text": "a" }, { "do": "home", "if": { "not_text": "b" } }], "observe": "none" })).planned(), None);
    }
}
