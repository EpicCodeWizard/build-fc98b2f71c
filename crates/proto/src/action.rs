//! Batch actions and their targets.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::approve::Act;

/// `[x, y, width, height]` in pixels of the last image returned for this phone.
pub type Region = [f32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextMatch {
    /// The whole line or label, ignoring case.
    Exact,
    /// Exact first, then contained in a line, then close spellings.
    #[default]
    Best,
    Contains,
    Fuzzy,
}

/// What an action points at. Give exactly one of `at`, `text`, `element` or `image`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Target {
    /// `[x, y]` in pixels of the last image you were given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 2]>,
    /// The `frame_id` of the image `at` refers to. If that spot has changed since, nothing is tapped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<u64>,
    /// A visible label. The server finds it on the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Which of several matches, from 1, top to bottom.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nth: Option<u32>,
    /// Prefer the match closest to this other label.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near: Option<String>,
    /// Only the nearest match under this other label, in its column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub below: Option<String>,
    /// Only the nearest match right of this other label, in its row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_of: Option<String>,
    /// Only look inside this area.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<Region>,
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub matching: Option<TextMatch>,
    /// A number from the last `elements` view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<u32>,
    /// A template id from `screen` with `save_template`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// What the screen shows, or the phone does. Used four ways: `if` looks once and skips the action, `expect` is proof and must not
/// hold before, `until` is a goal and ends a repetition, `assert` stops.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
#[schemars(description = "Skip the action unless this holds.")]
pub struct Condition {
    /// This text is on the screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// This text is not on the screen.
    #[serde(alias = "not_text", skip_serializing_if = "Option::is_none")]
    #[schemars(rename = "not_text")]
    pub gone: Option<String>,
    /// This app is in front. Name or bundle ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub app: Option<String>,
    /// Anything changes beyond the thing that was touched. The weakest proof.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[schemars(skip)]
    pub change: bool,
    /// Only look inside this area.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub region: Option<Region>,
}

impl Condition {
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.gone.is_none() && self.app.is_none() && !self.change
    }

    /// Something in it that no version answers yet.
    pub fn is_planned(&self) -> bool {
        self.app.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Top,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardMode {
    /// Lets the on-screen keyboard appear. No input until `attach`.
    Detach,
    Attach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SystemMenu {
    ControlCenter,
    NotificationCenter,
    LockScreen,
    Rotate,
    Shake,
    Mute,
    VolumeUp,
    VolumeDown,
    Screenshot,
    AppSwitcher,
}

/// One step on the phone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Do {
    Tap {
        #[serde(flatten)]
        target: Target,
        /// 2 marks a word, 3 a paragraph.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        count: Option<u32>,
    },
    DoubleTap {
        #[serde(flatten)]
        target: Target,
    },
    LongPress {
        #[serde(flatten)]
        target: Target,
        /// Default 800.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ms: Option<u64>,
    },
    /// Put a finger down until `release`, for 10 s at most.
    Press {
        #[serde(flatten)]
        target: Target,
    },
    /// Move the pointer, dragging if a finger is down.
    Move {
        #[serde(flatten)]
        target: Target,
        /// The finger may end near the side of the screen, where a row of a list runs its action, such as Delete.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    Release,
    /// The task is over: the phone goes back to its user, and is kept awake no longer.
    Done,
    /// Press, hold, move along the path, release.
    Drag {
        from: Target,
        to: Target,
        /// Hold before moving. Use about 600 to pick up an icon. Default 0.
        #[serde(default)]
        hold_ms: u64,
        /// Time spent moving. Default 400.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ms: Option<u64>,
        /// Through these places, in pixels of the last image.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(skip)]
        via: Vec<[f32; 2]>,
        /// Wait until the thing is seen to be picked up, and at the goal until room is made.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        lift: bool,
        /// Tap first: zooms maps with one finger, marks text.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        after_tap: bool,
        /// The finger may end near the side of the screen, where a row of a list runs its action, such as Delete.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// Two fingers around a place.
    #[schemars(skip)]
    Pinch {
        #[serde(flatten)]
        target: Target,
        /// How much larger. Below 1: smaller.
        #[serde(default = "one")]
        scale: f32,
        /// Clockwise.
        #[serde(default)]
        degrees: f32,
    },
    /// A quick flick that way. Without `from` it crosses whatever is in the middle, and a row there may open. Not sideways
    /// on a row of a list, unless its buttons are wanted: they open, to be tapped afterwards, and a row without any can open
    /// its page.
    Swipe {
        direction: Direction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Target>,
        /// How far, as a fraction of the screen. Default 0.5.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distance: Option<f32>,
        /// The finger may end near the side of the screen, where a row of a list runs its action, such as Delete.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// Show more in this direction: `down` is further down.
    Scroll {
        direction: Direction,
        /// Screens to move. Default 0.7.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        /// Scroll the list under this point.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Target>,
    },
    /// Scroll until the text or image is visible, or the list ends.
    ScrollTo {
        #[serde(flatten)]
        target: Target,
        /// Without it: down to the end, then up to the start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<Direction>,
        /// Default 15.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_scrolls: Option<u32>,
    },
    /// Type into the focused field. Tap the field first.
    Type {
        text: String,
        /// Read the field back and report differences. In doubt no Return is pressed.
        #[serde(default)]
        verify: bool,
        /// Keep the text out of logs and results.
        #[serde(default)]
        sensitive: bool,
        /// Allow line breaks. Each presses Return, which sends in chats.
        #[serde(default)]
        newlines: bool,
        /// Press Return afterwards.
        #[serde(default)]
        submit: bool,
        /// The field: its label, or its place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        into: Option<Target>,
        /// In place of what is in the field.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        replace: bool,
        /// Instead of `text`: the newest one-time code of this app, which is not shown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        code_from: Option<String>,
        /// The user agreed to sign in with that code.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        confirm: bool,
    },
    /// A key or shortcut, such as `return`, `esc`, `backspace`, `cmd+a`.
    Key {
        keys: String,
        /// Default 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u32>,
    },
    Home,
    Spotlight,
    /// Never shown.
    AppSwitcher,
    /// By name or bundle ID. Check that the right one opened.
    OpenApp {
        name: String,
        /// Quit it first if it runs.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fresh: bool,
    },
    /// Quit an app: what isn't saved is lost. Fine if it isn't running.
    CloseApp { name: String },
    /// Open a web address. App links need `confirm: true`.
    OpenUrl {
        url: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    SystemMenu { item: SystemMenu },
    /// Do nothing for a while. Prefer `wait_for`.
    Wait { ms: u64 },
    /// Wait until every given condition holds.
    WaitFor {
        /// This text appears.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// This text is gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gone: Option<String>,
        /// This template appears.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// The screen stops moving.
        #[serde(default)]
        stable: bool,
        /// Anything changes.
        #[serde(default)]
        change: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Region>,
        /// This app is in front.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        app: Option<String>,
        /// The user unlocked the phone. The batch ends there, without a picture, and nothing keeps the phone awake: they may
        /// want it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        unlocked: bool,
        /// This app sends a notification.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        notification: Option<String>,
        /// The first of these texts ends the wait.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(skip)]
        any: Vec<String>,
        /// The first of these texts ends the batch.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(skip)]
        stop_on: Vec<String>,
    },
    /// Stop the batch unless this holds now.
    Assert {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, alias = "not_text", skip_serializing_if = "Option::is_none")]
        #[schemars(rename = "not_text")]
        gone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        app: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        region: Option<Region>,
        /// One of these texts is enough.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(skip)]
        any: Vec<String>,
        /// The screen looks like this saved picture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        same_as: Option<String>,
        /// For `same_as`: areas that may differ.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(skip)]
        ignore: Vec<Region>,
        /// For `same_as`: percent of the area that may differ. Default 0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        most: Option<f32>,
        /// Note the result and go on.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        soft: bool,
    },
    /// Only for a screen that will be gone by the end of the batch.
    Screenshot {
        /// Into this file instead of the result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        save_to: Option<String>,
    },
    Zoom { region: Region },
    Keyboard { mode: KeyboardMode },
    /// The text of a long page, or with `text` only that row's. Ends at `until`, at `max` screens or where the page ends.
    #[schemars(skip)]
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<Direction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        region: Option<Region>,
        /// One long picture in this file instead of the text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        save_to: Option<String>,
    },
    /// To where the list begins or ends. On the wire: `scroll` with `to`.
    #[schemars(skip)]
    ScrollEnd {
        to: End,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Target>,
    },
    /// Rows to open one after the other; each has to lead to a new page.
    #[schemars(skip)]
    Go { path: Vec<String> },
    /// By a visible back arrow.
    #[schemars(skip)]
    Back {
        /// Default 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u32>,
    },
    /// Shows the buttons of a row and presses none.
    Reveal {
        #[serde(flatten)]
        target: Target,
        side: Side,
    },
    /// Opens a menu and takes one entry.
    Choose {
        #[serde(flatten)]
        target: Target,
        /// The entry, and before it those of the menus that lead there.
        path: Vec<String>,
        /// It opens by a long press.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hold: bool,
    },
    /// Turns one wheel to a value, or by so many rows.
    Pick {
        #[serde(flatten)]
        target: Target,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<i32>,
    },
    #[schemars(skip)]
    SetSwitch {
        #[serde(flatten)]
        target: Target,
        on: bool,
    },
    /// The knob to a share of its track, 0 to 100 from the left or from the bottom.
    SetSlider {
        #[serde(flatten)]
        target: Target,
        share: f32,
    },
    /// Presses the button with exactly this label in the box in front, once.
    #[schemars(skip)]
    Answer {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        confirm: bool,
    },
    /// Asks the user once for a whole task: what goes out, to whom and how often. What is exactly that then goes without another
    /// question, for 10 minutes. Several of these in a row are one question.
    #[schemars(skip)]
    AskUser {
        act: Act,
        /// As it is called on the phone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        /// Each by the name that the phone shows.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        who: Vec<String>,
        /// The text that is sent, the highest amount to pay, or what is deleted or allowed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// For each of `who`. Default 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u32>,
    },
    /// A saved script, with values as `key=value`.
    #[schemars(skip)]
    Run {
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        with: Vec<String>,
    },
    /// Stops for the user's yes; `resume` goes on.
    #[schemars(skip)]
    Pause,
    /// With `resume`: the step it stopped at is done, or not wanted.
    #[schemars(skip)]
    Skip,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Action {
    #[serde(flatten)]
    pub what: Do,
    /// Skip this action when it's false: for popups that may not appear.
    #[serde(default, rename = "if", skip_serializing_if = "Option::is_none")]
    pub only_if: Option<Condition>,
    /// For finding a target, or a wait. Default 3000, `wait_for` 8000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// `false`: don't wait for the screen to settle afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle: Option<bool>,
    /// Proof that it worked. If it holds already, nothing is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub expect: Option<Condition>,
    /// The goal: do it again until this holds, `max` times at most. If it holds already, nothing is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub until: Option<Condition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub max: Option<u32>,
    /// Go on when its target isn't there, and nothing was sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(skip)]
    pub optional: bool,
    /// This step sends, books, pays, calls or can't be undone, in the agent's words: what, to whom. The user is asked before it,
    /// also where the server wouldn't notice by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub ask: Option<String>,
}

impl From<Do> for Action {
    fn from(what: Do) -> Action {
        Action { what, only_if: None, timeout_ms: None, settle: None, expect: None, until: None, max: None, optional: false, ask: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Observe {
    #[default]
    Image,
    Text,
    Elements,
    None,
    /// The picture at half its size.
    #[schemars(skip)]
    Small,
    /// What is new since the view this client has.
    #[schemars(skip)]
    Changes,
}

pub const MAX_ACTIONS: usize = 50;
pub const MAX_BATCH_MS: u64 = 120_000;

fn one() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prd_example_parses() {
        let v: Vec<Action> = serde_json::from_str(
            r#"[{"do":"open_app","name":"Settings"},{"do":"tap","text":"General"},
                {"do":"tap","text":"Not Now","if":{"text":"Not Now"}},{"do":"tap","at":[10,20],"frame_id":7},
                {"do":"wait_for","text":"iOS","timeout_ms":8000},{"do":"home"}]"#,
        )
        .unwrap();
        assert_eq!(v[0].what, Do::OpenApp { name: "Settings".into(), fresh: false });
        assert_eq!(v[1].what, Do::Tap { target: Target { text: Some("General".into()), ..Target::default() }, count: None });
        assert_eq!(v[2].only_if.as_ref().unwrap().text.as_deref(), Some("Not Now"));
        assert_eq!(v[4].timeout_ms, Some(8000));
        assert_eq!(v[5].what, Do::Home);
    }
}
