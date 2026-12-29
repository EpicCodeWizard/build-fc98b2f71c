//! What can be said about a batch before the phone is touched.

use proto::*;

fn bad(i: usize, why: &str) -> Error {
    Error::new(Code::BadRequest, format!("Action {i}: {why}"))
}

fn check_target(i: usize, t: &Target) -> Result<()> {
    if [t.at.is_some(), t.text.is_some(), t.element.is_some(), t.image.is_some()].iter().filter(|k| **k).count() != 1 {
        return Err(bad(i, "give exactly one of `at`, `text`, `element` or `image`"));
    }
    if t.text.as_ref().is_some_and(|t| t.trim().is_empty()) {
        return Err(bad(i, "`text` is empty"));
    }
    if t.at.is_some_and(|p| !p.iter().all(|v| v.is_finite())) {
        return Err(bad(i, "`at` is not a position"));
    }
    if t.nth == Some(0) {
        return Err(bad(i, "`nth` counts from 1"));
    }
    t.region.map_or(Ok(()), |r| check_region(i, r))
}

fn check_region(i: usize, r: Region) -> Result<()> {
    if is_region(r) { Ok(()) } else { Err(bad(i, "a region is [x, y, width, height]")) }
}

pub fn is_region(r: Region) -> bool {
    r.iter().all(|v| v.is_finite()) && r[2] > 0.0 && r[3] > 0.0
}

pub fn validate(actions: &[Action]) -> Result<()> {
    if actions.is_empty() || actions.len() > MAX_ACTIONS {
        return Err(Error::new(Code::BadRequest, format!("A batch has 1 to {MAX_ACTIONS} actions, this one has {}", actions.len())));
    }
    for (i, a) in actions.iter().enumerate() {
        match &a.what {
            Do::Tap { count: Some(n), .. } if !(1..=3).contains(n) => return Err(bad(i, "`count` is 1 to 3")),
            Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } | Do::Move { target, .. } => check_target(i, target)?,
            Do::Reveal { target, .. } | Do::SetSwitch { target, .. } => check_target(i, target)?,
            Do::Pick { target, value, by } => {
                check_target(i, target)?;
                if value.is_some() == by.is_some() {
                    return Err(bad(i, "`pick` needs one of `value` and `by`"));
                }
            }
            Do::Choose { target, path, .. } => {
                check_target(i, target)?;
                if path.is_empty() || path.iter().any(|p| p.trim().is_empty()) {
                    return Err(bad(i, "`choose` needs `item`"));
                }
            }
            Do::SetSlider { target, share } => {
                check_target(i, target)?;
                if !(0.0..=100.0).contains(share) {
                    return Err(bad(i, "`share` is 0 to 100"));
                }
            }
            Do::Drag { from, to, hold_ms, ms, via, .. } => {
                check_target(i, from)?;
                check_target(i, to)?;
                if via.len() > 60 || via.iter().flatten().any(|v| !v.is_finite()) {
                    return Err(bad(i, "`via` is a list of up to 60 [x, y]"));
                }
                // anything held is let go after 10 s
                if hold_ms.saturating_add(ms.unwrap_or(0)) > 9000 {
                    return Err(bad(i, "a drag takes at most 9000 ms, holding included"));
                }
            }
            Do::Swipe { from: at, distance: far, .. } | Do::Scroll { at, amount: far, .. } => {
                at.as_ref().map_or(Ok(()), |t| check_target(i, t))?;
                if far.is_some_and(|d| !(d > 0.0 && d <= 10.0)) {
                    return Err(bad(i, "the distance has to be above 0 and at most 10 screens"));
                }
            }
            Do::ScrollTo { target, .. } => {
                check_target(i, target)?;
                if target.text.is_none() && target.image.is_none() {
                    return Err(bad(i, "`scroll_to` needs `text` or `image`"));
                }
            }
            Do::WaitFor { text, gone, image, stable, change, region, unlocked, notification, any, stop_on, .. } => {
                let screen = text.is_some() || gone.is_some() || image.is_some() || *stable || *change || !any.is_empty();
                if !screen && !unlocked && notification.is_none() {
                    return Err(bad(i, "`wait_for` needs something to wait for"));
                }
                if text.is_some() && !any.is_empty() {
                    return Err(bad(i, "give `text` or `any`, not both"));
                }
                // a locked phone has nothing else to show
                if *unlocked && (screen || !stop_on.is_empty() || notification.is_some()) {
                    return Err(bad(i, "`unlocked` stands alone: wait for the rest in the next step"));
                }
                if text.iter().chain(gone).chain(notification).chain(any).chain(stop_on).any(|t| t.trim().is_empty()) {
                    return Err(bad(i, "a text to wait for is empty"));
                }
                region.map_or(Ok(()), |r| check_region(i, r))?;
            }
            Do::Assert { text: None, gone: None, image: None, any, app: None, same_as: None, .. } if any.is_empty() => return Err(bad(i, "`assert` needs `text`, `gone`, `any` or `image`")),
            Do::Assert { region: Some(r), .. } => check_region(i, *r)?,
            Do::Skip => return Err(bad(i, "`skip` goes with `resume`, alone, for the step that a batch stopped at")),
            Do::Zoom { region } => check_region(i, *region)?,
            Do::Wait { ms } if *ms > MAX_BATCH_MS => return Err(bad(i, "a wait is at most 120000 ms")),
            Do::Key { keys, times } if keys.trim().is_empty() || times.is_some_and(|t| t == 0 || t > 200) => {
                return Err(bad(i, "`keys` is empty, or `times` is not 1 to 200"));
            }
            Do::OpenUrl { url, confirm } => drop(crate::address::check(url, *confirm).map_err(|e| Error { detail: format!("Action {i}: {}", e.detail), ..e })?),
            // never quoted: it may be private
            Do::Type { text, newlines: false, .. } if text.contains(['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']) => {
                return Err(bad(i, "a line break presses Return, which sends in chats. Pass `newlines: true` in a text editor, or type the lines one by one. Nothing was typed"));
            }
            Do::OpenApp { name: s, .. } | Do::CloseApp { name: s } if s.trim().is_empty() || s.contains(['\n', '\r']) => return Err(bad(i, "that can't be opened")),
            _ => {}
        }
        check_proof(i, a)?;
    }
    Ok(())
}

/// `until` presses these again and again. Other steps that take it have a way of their own.
pub fn repeats(a: &Do) -> bool {
    matches!(a, Do::Tap { .. } | Do::Swipe { .. } | Do::Key { .. })
}

/// The phone may be locked meanwhile, and nobody but the user opens it.
pub fn waits_for_user(a: &Do) -> bool {
    matches!(a, Do::WaitFor { unlocked: true, .. })
}

fn check_condition(i: usize, name: &str, c: &Condition) -> Result<()> {
    if c.is_empty() {
        return Err(bad(i, &format!("`{name}` needs `text`, `gone` or `change`")));
    }
    if [&c.text, &c.gone].into_iter().flatten().any(|t| t.trim().is_empty()) {
        return Err(bad(i, &format!("a text in `{name}` is empty")));
    }
    c.region.map_or(Ok(()), |r| check_region(i, r))
}

/// Proof, goal and repetition, and which steps can have them.
fn check_proof(i: usize, a: &Action) -> Result<()> {
    if let Some(c) = &a.only_if {
        if c.is_empty() {
            return Err(bad(i, "`if` needs `text` or `gone`"));
        }
        if c.change {
            return Err(bad(i, "`if` can't have `change`: it looks once, and has nothing to compare with"));
        }
        check_condition(i, "if", c)?;
    }
    let hidden = matches!(a.what, Do::Spotlight | Do::AppSwitcher | Do::SystemMenu { item: SystemMenu::AppSwitcher });
    if let Some(c) = &a.expect {
        check_condition(i, "expect", c)?;
        if looks_only(&a.what) || hidden || matches!(a.what, Do::Press { .. } | Do::Move { .. } | Do::Keyboard { .. }) {
            return Err(bad(i, &format!("`{}` can't have `expect`", name(&a.what))));
        }
        if a.until.is_some() {
            return Err(bad(i, "give `expect` or `until`, not both: `expect` proves one input, `until` repeats it"));
        }
    }
    let own = matches!(a.what, Do::Read { .. } | Do::Back { .. } | Do::SetSlider { .. });
    if let Some(c) = &a.until {
        check_condition(i, "until", c)?;
        if !repeats(&a.what) && !own {
            return Err(bad(i, &format!("`{}` can't have `until`", name(&a.what))));
        }
        // a text on the way, or the title of a page
        if matches!(a.what, Do::Read { .. } | Do::Back { .. }) && (c.text.is_none() || c.gone.is_some() || c.change || c.region.is_some()) {
            return Err(bad(i, &format!("`until` of `{}` takes a text and nothing else", name(&a.what))));
        }
    }
    match a.max {
        Some(_) if a.until.is_none() && !own => Err(bad(i, "`max` goes with `until`")),
        Some(m) if m == 0 || m > 50 => Err(bad(i, "`max` is 1 to 50")),
        _ => Ok(()),
    }
}

/// Where it broke off, some of it can have reached the phone, and all of it again would be too much.
pub fn may_be_half_done(a: &Do) -> bool {
    !looks_only(a) && !matches!(a, Do::Home | Do::Spotlight | Do::AppSwitcher | Do::OpenApp { .. } | Do::OpenUrl { .. } | Do::SystemMenu { .. } | Do::Move { .. } | Do::Scroll { .. } | Do::ScrollTo { .. } | Do::ScrollEnd { .. } | Do::Keyboard { .. })
}

/// Nothing on the phone changes by it.
pub fn looks_only(a: &Do) -> bool {
    matches!(a, Do::Wait { .. } | Do::WaitFor { .. } | Do::Assert { .. } | Do::Screenshot { .. } | Do::Zoom { .. } | Do::Pause | Do::Skip)
}

/// It sends something to the phone. Letting go of a finger is always allowed.
pub fn sends(a: &Do) -> bool {
    !looks_only(a) && !matches!(a, Do::Release)
}

/// It passes through Spotlight or the app switcher, or can: iOS goes from an app that was opened in Spotlight back there.
pub fn goes_private(a: &Do) -> bool {
    match a {
        Do::Home | Do::Spotlight | Do::AppSwitcher | Do::OpenApp { .. } | Do::CloseApp { .. } | Do::OpenUrl { .. } => true,
        Do::SystemMenu { item } => *item == SystemMenu::AppSwitcher,
        // their keys
        Do::Key { keys, .. } => {
            let k: Vec<String> = keys.to_ascii_lowercase().split('+').map(|p| p.trim().to_owned()).collect();
            k.len() > 1 && k.last().is_some_and(|l| matches!(l.as_str(), "space" | "h" | "tab"))
        }
        _ => false,
    }
}

/// It needs something on the screen to be read, or shows it.
pub fn looks_at(a: &Do) -> bool {
    let found = |t: &Target| t.text.is_some() || t.image.is_some();
    match a {
        Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } | Do::Move { target, .. } => found(target),
        Do::Drag { from, to, .. } => found(from) || found(to),
        Do::Swipe { from, .. } => from.as_ref().is_some_and(found),
        Do::WaitFor { text, gone, image, any, stop_on, .. } => text.is_some() || gone.is_some() || image.is_some() || !any.is_empty() || !stop_on.is_empty(),
        Do::Scroll { .. } | Do::ScrollTo { .. } | Do::Type { .. } | Do::Assert { .. } | Do::Screenshot { .. } | Do::Zoom { .. } => true,
        Do::Read { .. } | Do::ScrollEnd { .. } | Do::Go { .. } | Do::Back { .. } | Do::Reveal { .. } | Do::Choose { .. } | Do::Pick { .. } | Do::SetSwitch { .. } | Do::SetSlider { .. } | Do::Answer { .. } => true,
        _ => false,
    }
}

/// The step looks for its own target, so nothing needs to settle first.
pub fn looks_itself(a: &Action) -> bool {
    let found = |t: &Target| t.text.is_some() || t.image.is_some();
    a.only_if.is_none()
        && a.until.is_none()
        && match &a.what {
            Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } | Do::Move { target, .. } => found(target),
            Do::Drag { from, .. } => found(from),
            Do::WaitFor { .. } | Do::Wait { .. } | Do::Release => true,
            _ => false,
        }
}

pub fn item(i: SystemMenu) -> &'static str {
    match i {
        SystemMenu::ControlCenter => "control_center",
        SystemMenu::NotificationCenter => "notification_center",
        SystemMenu::LockScreen => "lock_screen",
        SystemMenu::Rotate => "rotate",
        SystemMenu::Shake => "shake",
        SystemMenu::Mute => "mute",
        SystemMenu::VolumeUp => "volume_up",
        SystemMenu::VolumeDown => "volume_down",
        SystemMenu::Screenshot => "screenshot",
        SystemMenu::AppSwitcher => "app_switcher",
    }
}

pub fn name(a: &Do) -> &'static str {
    match a {
        Do::Tap { .. } => "tap",
        Do::DoubleTap { .. } => "double_tap",
        Do::LongPress { .. } => "long_press",
        Do::Press { .. } => "press",
        Do::Move { .. } => "move",
        Do::Release => "release",
        Do::Drag { .. } => "drag",
        Do::Swipe { .. } => "swipe",
        Do::Scroll { .. } => "scroll",
        Do::ScrollTo { .. } => "scroll_to",
        Do::Type { .. } => "type",
        Do::Key { .. } => "key",
        Do::Home => "home",
        Do::Spotlight => "spotlight",
        Do::AppSwitcher => "app_switcher",
        Do::OpenApp { .. } => "open_app",
        Do::OpenUrl { .. } => "open_url",
        Do::SystemMenu { .. } => "system_menu",
        Do::Wait { .. } => "wait",
        Do::WaitFor { .. } => "wait_for",
        Do::Assert { .. } => "assert",
        Do::Screenshot { .. } => "screenshot",
        Do::CloseApp { .. } => "close_app",
        Do::Read { .. } => "read",
        Do::ScrollEnd { .. } => "scroll_end",
        Do::Go { .. } => "go",
        Do::Back { .. } => "back",
        Do::Reveal { .. } => "reveal",
        Do::Choose { .. } => "choose",
        Do::Pick { .. } => "pick",
        Do::SetSwitch { .. } => "set_switch",
        Do::SetSlider { .. } => "set_slider",
        Do::Answer { .. } => "answer",
        Do::Run { .. } => "run",
        Do::Pause => "pause",
        Do::Skip => "skip",
        Do::Zoom { .. } => "zoom",
        Do::Keyboard { .. } => "keyboard",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refuse(json: &str) {
        let v: Vec<Action> = serde_json::from_str(json).unwrap();
        assert_eq!(validate(&v).unwrap_err().code, Code::BadRequest, "{json}");
    }

    #[test]
    fn refuses_what_makes_no_sense() {
        refuse("[]");
        refuse(r#"[{"do":"tap"}]"#);
        refuse(r#"[{"do":"tap","at":[1,2],"text":"a"}]"#);
        refuse(r#"[{"do":"home"},{"do":"tap","text":" "}]"#);
        refuse(r#"[{"do":"tap","text":"a","nth":0}]"#);
        refuse(r#"[{"do":"wait_for"}]"#);
        refuse(r#"[{"do":"assert"}]"#);
        refuse(r#"[{"do":"scroll","direction":"down","amount":0}]"#);
        refuse(r#"[{"do":"scroll_to","at":[1,2]}]"#);
        refuse(r#"[{"do":"zoom","region":[0,0,0,5]}]"#);
        refuse(r#"[{"do":"home","if":{}}]"#);
        refuse(r#"[{"do":"open_url","url":"a\nb"}]"#);
        refuse(r#"[{"do":"home","if":{"change":true}}]"#);
        refuse(r#"[{"do":"home"},{"do":"skip"}]"#);
        refuse(r#"[{"do":"home","expect":{}}]"#);
        refuse(r#"[{"do":"home","expect":{"text":" "}}]"#);
        refuse(r#"[{"do":"assert","text":"a","expect":{"text":"b"}}]"#);
        refuse(r#"[{"do":"spotlight","expect":{"text":"b"}}]"#);
        refuse(r#"[{"do":"tap","text":"a","expect":{"text":"b"},"until":{"text":"b"}}]"#);
        refuse(r#"[{"do":"home","until":{"text":"b"}}]"#);
        refuse(r#"[{"do":"read","until":{"gone":"b"}}]"#);
        refuse(r#"[{"do":"back","until":{"text":"b","change":true}}]"#);
        refuse(r#"[{"do":"tap","text":"a","max":3}]"#);
        refuse(r#"[{"do":"tap","text":"a","until":{"text":"b"},"max":0}]"#);
        refuse(r#"[{"do":"wait_for","text":"a","any":["b"]}]"#);
        refuse(r#"[{"do":"wait_for","stop_on":["b"]}]"#);
        refuse(r#"[{"do":"wait_for","any":[""]}]"#);
        refuse(r#"[{"do":"wait_for","unlocked":true,"text":"a"}]"#);
        refuse(r#"[{"do":"assert","soft":true}]"#);
        assert!(validate(&vec![Action::from(Do::Home); 50]).is_ok());
        assert!(validate(&vec![Action::from(Do::Home); 51]).is_err());
    }
}
