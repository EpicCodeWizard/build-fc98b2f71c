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
    if let Some(l) = t.below.as_ref().or(t.right_of.as_ref()) {
        if t.text.is_none() || l.trim().is_empty() {
            return Err(bad(i, "`below` and `right_of` name another label, and go with `text`"));
        }
        if t.below.is_some() && t.right_of.is_some() || t.near.is_some() || t.nth.is_some() {
            return Err(bad(i, "give one of `near`, `below`, `right_of` and `nth`"));
        }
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
            Do::Done if i + 1 < actions.len() => return Err(bad(i, "`done` hands the phone back, so it comes last")),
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
            Do::Assert { text: None, gone: None, image: None, any, app: None, same_as: None, .. } if any.is_empty() => return Err(bad(i, "`assert` needs `text`, `gone`, `any`, `image` or `same_as`")),
            Do::Assert { same_as: None, ignore, most, .. } if !ignore.is_empty() || most.is_some() => return Err(bad(i, "`ignore` and `most` go with `same_as`")),
            Do::Assert { region, ignore, most, .. } => {
                region.iter().chain(ignore).try_for_each(|r| check_region(i, *r))?;
                if most.is_some_and(|m| !(0.0..=100.0).contains(&m)) {
                    return Err(bad(i, "`most` is 0 to 100 percent"));
                }
            }
            // before anything is sent
            Do::Screenshot { save_to: Some(to) } => drop(crate::saved::place(to, &["png", "jpg", "jpeg"], winbase::local_now()).map_err(|e| Error { detail: format!("Action {i}: {}", e.detail), ..e })?),
            Do::AskUser { .. } => wish(&a.what).map_or(Ok(()), |w| w.check()).map_err(|e| bad(i, e))?,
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
        check_beside(i, &a.what)?;
        check_proof(i, a)?;
    }
    Ok(())
}

/// What the user is asked for by this step.
pub(crate) fn wish(a: &Do) -> Option<crate::task::Wish> {
    let Do::AskUser { act, app, who, text, times } = a else { return None };
    Some(crate::task::Wish { act: *act, app: app.clone(), who: who.clone(), text: text.clone(), times: times.unwrap_or(1) })
}

/// The other steps find their targets in ways of their own, which would pass these over in silence.
fn check_beside(i: usize, a: &Do) -> Result<()> {
    let placed = |t: &Target| t.below.is_some() || t.right_of.is_some();
    let other = match a {
        Do::Reveal { target, .. } | Do::SetSwitch { target, .. } | Do::Pick { target, .. } | Do::Choose { target, .. } | Do::SetSlider { target, .. } | Do::ScrollTo { target, .. } => placed(target),
        Do::Scroll { at, .. } | Do::ScrollEnd { at, .. } => at.as_ref().is_some_and(placed),
        Do::Type { into, .. } => into.as_ref().is_some_and(placed),
        _ => false,
    };
    if other { Err(bad(i, "`below` and `right_of` work on tap, double_tap, long_press, press, move, drag and swipe")) } else { Ok(()) }
}

/// When a step that the agent marked with `ask` brings the question.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Asks {
    /// Before anything of it: it has a way of its own, with several inputs and looks between them, or none that says what it does.
    #[default]
    First,
    /// At its one press, when it is known what lies under the finger.
    Press,
    /// At the Return, when the text stands there.
    Return,
    /// It asks in words of its own, or sends nothing.
    Own,
}

pub(crate) fn asks(a: &Do) -> Asks {
    match a {
        Do::Tap { .. } | Do::DoubleTap { .. } | Do::LongPress { .. } | Do::Press { .. } | Do::Release | Do::Swipe { .. } | Do::Drag { .. } | Do::SetSwitch { .. } | Do::Answer { .. } => Asks::Press,
        Do::Key { keys, .. } if crate::pass::presses_return(keys) => Asks::Return,
        Do::Type { code_from: Some(_), .. } | Do::AskUser { .. } => Asks::Own,
        Do::OpenUrl { url, confirm } if matches!(crate::address::check(url, *confirm), Ok(crate::address::Address::Link(_))) => Asks::Own,
        Do::Type { text, submit, .. } if *submit || text.contains(['\n', '\r']) => Asks::Return,
        a if looks_only(a) => Asks::Own,
        _ => Asks::First,
    }
}

/// A step in words, for the question about all of it, and the text that it types. Secrets are only counted.
pub(crate) fn in_words(a: &Do) -> (String, Option<String>) {
    let on = |t: &Target| t.text.as_ref().map(|t| format!(" '{t}'")).unwrap_or_default();
    let place = |t: &Target| match (&t.text, t.at, t.element) {
        (Some(_), ..) => on(t),
        (_, Some([x, y]), _) => format!(" the point {x:.0}, {y:.0}"),
        (_, _, Some(n)) => format!(" element {n}"),
        _ => " a picture".into(),
    };
    let what = match a {
        Do::Home => "Go to the Home Screen".into(),
        Do::Spotlight => "Open Spotlight".into(),
        Do::AppSwitcher => "Open the app switcher".into(),
        Do::OpenApp { name, .. } => format!("Open the app '{name}'"),
        Do::CloseApp { name } => format!("Close the app '{name}'"),
        Do::OpenUrl { url, .. } => format!("Open the address {}", url.trim()),
        Do::SystemMenu { item } => format!("Do '{item:?}' of the system menu"),
        Do::Type { text, sensitive, .. } => {
            let t = if *sensitive { format!("[{} characters that are kept secret]", text.chars().count()) } else { text.clone() };
            return ("Type a text".into(), Some(t));
        }
        Do::Key { keys, times } => format!("Press the keys {keys}{}", times.filter(|n| *n > 1).map(|n| format!(", {n} times")).unwrap_or_default()),
        Do::Go { path } => format!("Go to {}", path.join(" > ")),
        Do::Back { .. } => "Go back".into(),
        Do::Choose { target, path, .. } => format!("Choose {} in the menu of{}", path.join(" > "), on(target)),
        Do::Pick { target, value, by } => {
            let to = value.as_ref().map(|v| format!(" to '{v}'")).or_else(|| by.map(|n| format!(" by {n}"))).unwrap_or_default();
            format!("Turn the wheel{}{to}", on(target))
        }
        Do::SetSlider { target, share } => format!("Set the slider{} to {:.0}%", on(target), share * 100.0),
        Do::Swipe { direction, from, distance, .. } => {
            let far = distance.map(|d| format!(" over {:.0}% of the screen", d * 100.0)).unwrap_or_default();
            format!("Swipe {}{}{far}", format!("{direction:?}").to_lowercase(), from.as_ref().map(|t| format!(" from{}", place(t))).unwrap_or_default())
        }
        Do::Drag { from, to, .. } => format!("Drag a finger from{} to{}", place(from), place(to)),
        Do::Reveal { target, .. } => format!("Show the buttons of the row{}", on(target)),
        a => format!("Do the step `{}`", name(a)),
    };
    (what, None)
}

/// How a finger comes down in this step. It is in every question about it, as a yes to a tap is none to a long press.
pub(crate) fn finger(a: &Do) -> String {
    match a {
        Do::DoubleTap { .. } => "Double-tap".into(),
        Do::LongPress { .. } => "Press and hold".into(),
        Do::Press { .. } => "Put a finger down on".into(),
        Do::Tap { count: Some(n), .. } if *n > 1 => format!("Tap {n} times"),
        _ => "Tap".into(),
    }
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
    matches!(a, Do::Wait { .. } | Do::WaitFor { .. } | Do::Assert { .. } | Do::Screenshot { .. } | Do::Zoom { .. } | Do::AskUser { .. } | Do::Pause | Do::Skip | Do::Done)
}

/// It types what nobody may see.
pub fn types_secret(a: &Do) -> bool {
    matches!(a, Do::Type { code_from: Some(_), .. } | Do::Type { sensitive: true, .. })
}

/// It sends something to the phone. Letting go of a finger is always allowed.
pub fn sends(a: &Do) -> bool {
    !looks_only(a) && !matches!(a, Do::Release)
}

/// What a key can do, by the chord that the hands send: they take its parts in any order, repeated and by other names.
#[derive(Clone, Copy, Default)]
pub struct Key {
    mods: u8,
    usage: u8,
    globe: bool,
}

impl Key {
    pub fn of(keys: &str) -> Key {
        let s = input::keys::chord(keys).unwrap_or_default();
        // the hands have none
        let globe = keys.to_ascii_lowercase().split('+').any(|p| matches!(p.trim(), "globe" | "fn"));
        Key { mods: s.mods, usage: s.usage, globe }
    }

    /// With Ctrl or Cmd, which can be swapped on the phone.
    pub fn commands(self) -> bool {
        self.mods & (input::keys::CMD | input::keys::CTRL) != 0
    }

    /// Cmd+Space, whatever else is held.
    pub fn spotlight(self) -> bool {
        self.commands() && self.usage == 0x2C
    }

    /// Cmd+H.
    pub fn home(self) -> bool {
        self.mods == input::keys::CMD && self.usage == 0x0B
    }

    pub fn is_return(self) -> bool {
        self.usage == 0x28
    }

    /// A letter, a digit, a sign or a space.
    pub fn types(self) -> bool {
        !self.commands() && matches!(self.usage, 0x04..=0x27 | 0x2C..=0x38)
    }

    pub fn globe(self) -> bool {
        self.globe
    }

    /// Space, H or Tab with something held: Spotlight, Home, the app switcher.
    pub fn leaves(self) -> bool {
        self.globe || self.mods != 0 && matches!(self.usage, 0x2C | 0x0B | 0x2B)
    }
}

/// It passes through Spotlight or the app switcher, or can: iOS goes from an app that was opened in Spotlight back there.
pub fn goes_private(a: &Do) -> bool {
    match a {
        Do::Home | Do::Spotlight | Do::AppSwitcher | Do::OpenApp { .. } | Do::CloseApp { .. } | Do::OpenUrl { .. } => true,
        Do::SystemMenu { item } => *item == SystemMenu::AppSwitcher,
        // their keys
        Do::Key { keys, .. } => Key::of(keys).leaves(),
        _ => false,
    }
}

/// A finger goes down.
pub fn is_finger(a: &Do) -> bool {
    matches!(a, Do::Tap { .. } | Do::DoubleTap { .. } | Do::LongPress { .. } | Do::Press { .. } | Do::Drag { .. } | Do::Swipe { .. } | Do::Scroll { .. } | Do::ScrollTo { .. })
}

/// `at`: a target's place as parts of the picture, if it was given as one. A movement up from the bottom edge leads Home or
/// to the app switcher.
pub fn from_the_edge(a: &Do, at: impl Fn(&Target) -> Option<(f32, f32)>) -> bool {
    let low = |t: &Target| at(t).is_none_or(|p| p.1 > 0.94);
    match a {
        Do::Drag { from, to, .. } => at(from).is_some() && low(from) && at(to).is_none_or(|p| p.1 < 0.9),
        Do::Swipe { direction: Direction::Up, from: Some(t), .. } => at(t).is_some() && low(t),
        // it can go anywhere from there
        Do::Press { target } => at(target).is_some() && low(target),
        _ => false,
    }
}

/// On the Home Screen, with the names of its apps and their places as parts of the picture: this can open Spotlight. Its
/// button has another name in every language, so whatever is no app counts.
pub fn leaves_home(a: &Do, icons: &[(String, vision::Rect)], at: impl Fn(&Target) -> Option<(f32, f32)>) -> bool {
    let app = |t: &Target| match (&t.text, at(t)) {
        (Some(n), _) => icons.iter().any(|i| i.0.eq_ignore_ascii_case(n.trim())),
        // the icon stands above its name, as wide as a quarter of the screen at most
        (None, Some(p)) => icons.iter().any(|(_, r)| (r.center().0 - p.0).abs() < 0.1 && p.1 < r.bottom() && p.1 > r.y - 0.1),
        _ => false,
    };
    match a {
        Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } => !app(target),
        Do::Swipe { direction, .. } | Do::Scroll { direction, .. } => matches!(direction, Direction::Up | Direction::Down),
        Do::Drag { from, to, .. } => match (at(from), at(to)) {
            (Some(p), Some(q)) => (q.1 - p.1).abs() > (q.0 - p.0).abs(),
            _ => true,
        },
        _ => true,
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
            Do::WaitFor { .. } | Do::Wait { .. } | Do::Release | Do::Done => true,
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
        Do::Done => "done",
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
        Do::AskUser { .. } => "ask_user",
        Do::Pause => "pause",
        Do::Skip => "skip",
        Do::Zoom { .. } => "zoom",
        Do::Keyboard { .. } => "keyboard",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(v: serde_json::Value) -> Do {
        serde_json::from_value::<Action>(v).unwrap().what
    }

    #[test]
    fn what_can_open_spotlight_on_the_home_screen() {
        let icons = [("Notes".to_owned(), vision::Rect::new(0.1, 0.14, 0.1, 0.01))];
        let at = |t: &Target| t.at.map(|p| (p[0], p[1]));
        for (yes, v) in [
            (false, serde_json::json!({ "do": "tap", "text": "notes" })),
            (true, serde_json::json!({ "do": "tap", "text": "Search" })),
            (true, serde_json::json!({ "do": "tap", "text": "Suchen" })),
            (false, serde_json::json!({ "do": "tap", "at": [0.15, 0.1] })),
            (true, serde_json::json!({ "do": "tap", "at": [0.5, 0.82] })),
            (true, serde_json::json!({ "do": "tap", "element": 3 })),
            (true, serde_json::json!({ "do": "swipe", "direction": "down" })),
            (false, serde_json::json!({ "do": "swipe", "direction": "left" })),
            (true, serde_json::json!({ "do": "press", "at": [0.15, 0.1] })),
            (false, serde_json::json!({ "do": "drag", "from": { "at": [0.8, 0.5] }, "to": { "at": [0.2, 0.52] } })),
            (true, serde_json::json!({ "do": "drag", "from": { "at": [0.5, 0.3] }, "to": { "at": [0.5, 0.6] } })),
        ] {
            assert_eq!(leaves_home(&act(v.clone()), &icons, at), yes, "{v}");
        }
        for (yes, v) in [
            (true, serde_json::json!({ "do": "drag", "from": { "at": [0.5, 0.99] }, "to": { "at": [0.5, 0.5] } })),
            (false, serde_json::json!({ "do": "drag", "from": { "at": [0.5, 0.7] }, "to": { "at": [0.5, 0.2] } })),
            (true, serde_json::json!({ "do": "swipe", "direction": "up", "from": { "at": [0.5, 0.98] } })),
            (false, serde_json::json!({ "do": "swipe", "direction": "up" })),
            (false, serde_json::json!({ "do": "tap", "at": [0.5, 0.98] })),
        ] {
            assert_eq!(from_the_edge(&act(v.clone()), at), yes, "{v}");
        }
    }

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
