//! The answers of `help`, and the one line of usage in the error of a wrong call.

use std::fmt::Write;

use proto::item::ACTIONS;
use proto::{Code, Error, SystemMenu};
use serde_json::Value;

use crate::schema;
use crate::table::{Entry, ORDER, TABLE, VERBS};

/// To an action, or to an area behind its lines; said only if the part it is about works (`tap.until`).
const NOTES: &[(&str, &str, &str)] = &[
    ("touch", "", "A target can also be an `element` or `image` that `screen` gave an id, lie in a `region` [x,y,w,h], `match` exact, or mean an older picture by `frame_id`. `settle` false: don't wait for the screen to rest first"),
    ("tap", "tap.count", "`count` 2 marks a word, 3 a paragraph"),
    ("long_press", "", "`ms`: default 800"),
    ("drag", "", "held and exact, to `to_text` or `to_at`"),
    ("drag", "drag.via", "`via` [[x,y],...]: a path"),
    ("drag", "drag.lift", "`lift`: waits until the thing is picked up (reorder, move)"),
    ("drag", "drag.after_tap", "`after_tap`: taps first (one-finger map zoom, marking text)"),
    ("swipe", "", "a quick flick, `amount` a share of the screen. Without a start it crosses what is in the middle, and a row there may open. Sideways on a list row shows its buttons, to be tapped afterwards; on a row without any it can open the page. To the right it can leave the page: from iOS 26 a sideways move anywhere in the content goes back"),
    ("swipe", "swipe.confirm", "`confirm` (drag and move too): it may end near the side of the screen, where a row runs its action, such as Delete"),
    ("press", "", "the finger stays down until `release`, at most 10 s; `move` drags it"),
    ("zoom", "", "[x,y,w,h] of the picture, enlarged"),
    ("screenshot", "", "only for a screen that is gone by the end"),
    ("screenshot", "screenshot.save_to", "`save_to`: a .png or .jpg"),
    ("keyboard", "", "`value` detach: the on-screen keyboard can appear, no input until attach"),
    ("app_switcher", "", "never shown to you"),
    ("wait", "", "better `wait_for`"),
    ("open_app", "", "name or bundle ID"),
    ("open_app", "open_app.fresh", "`fresh`: quits it first"),
    ("open_url", "", "web addresses; app links need `confirm`"),
    ("touch", "tap.until", "`until` + `max` (tap, swipe, key): repeats until it holds, one at a time. Never for sending, buying or deleting."),
    ("scroll", "", "`direction` down shows what is further down; `amount` in screens, default 0.7"),
    ("scroll", "scroll.to", "`to`: top or end"),
    ("scroll_to", "", "without `direction`: to the end, then to the start"),
    ("read", "", "text of a long page, scrolling; gaps are marked. With `text`: only that row's value. Reading a chat can mark it as read: tell the user first. A list that changes while it is read can miss or repeat a row without a warning, about 1 in 1,000"),
    ("read", "read.save_to", "`save_to`: one long picture instead"),
    ("go", "", "[\"General\",\"About\"]: each must open a page; exact labels in the phone's language, never a row that sends, buys, deletes or signs out. Opening a chat can mark it as read: tell the user first"),
    ("back", "", "by a visible back arrow only; `until`: the title of the page to stop at"),
    ("reveal", "", "shows a row's buttons on that side, presses none"),
    ("type", "", "into the field that has the focus: tap it first. `verify` reads it back; `sensitive` keeps it out of logs; `newlines` allows line breaks, which send in chats"),
    ("type", "type.into", "`into`: the field's label, one step per field; all are read back at the end"),
    ("type", "type.replace", "`replace` with an empty text clears it"),
    ("type", "type.code_from", "`code_from` an app, with `confirm`: its newest one-time code, not shown to you"),
    ("choose", "", "opens a menu and takes `item`; `path` for submenus; `hold`: a long press opens it"),
    ("pick", "", "one wheel to one `value`, or on `by` so many rows. Order: year, month, day / hour, minute, AM/PM"),
    ("set_slider", "", "`share` 0 to 100, from the left or from below"),
    ("ask_user", "", "one question for a whole task, several in a row are one question too. `act`: send, call, book, buy, delete, allow; `app` as the phone calls it, opened with `open_app`; `who`: each name as the phone shows it; `text`: exactly what is sent, the highest amount to pay (`40 €`), or what is deleted or allowed. Files: `who` is `path`, or `path of app`; `times` for each, default 1. Holds 10 minutes, or until `done`. Not needed for a single press: that is asked about by itself"),
    ("answer", "", "presses the button with exactly this label in the box in front, once. Buttons that allow, buy or subscribe need `confirm`"),
    ("popups", "answer", "If a box stops any step, the error lists its text and buttons."),
    ("wait_for", "", "all that is given must hold; 8 s unless `timeout_ms`. `stable`: the screen rests; `change`: anything changes; `region`: only there, also in `if`, `expect`, `until`"),
    ("wait_for", "wait_for.any", "`any`: the first of these ends the wait; `stop_on`: the first of these ends the batch"),
    ("wait_for", "wait_for.unlocked", "`unlocked`: the user unlocks the phone; `notification`: this app sends one"),
    ("assert", "", "must hold now, or the batch stops"),
    ("assert", "assert.soft", "`soft`: notes it and goes on"),
    ("assert", "assert.same_as", "`same_as`: a saved picture; `ignore` areas, `most` percent may differ"),
    ("pause", "", "stops for the user's yes; go on with `resume`"),
    ("scripts", "", "The same steps on one entry after the other: write them out in one batch for as many entries as there may be. Each step gets an `if` on a text that is there only while an entry is left (`left`, `Message`), and an `expect`: what isn't needed is skipped, and the first that doesn't work ends it. Not for sending, buying or deleting"),
    ("skip", "", "with `resume`: leaves out the step that failed"),
    ("last_batch", "", "what was done if an answer got lost"),
    ("info", "", "model, iOS, language, locked or not, time, charge, free space. Everything else, such as the serial number, is on the phone's screen: Settings, General, About"),
    ("info", "info.with", "`with`: "),
    ("diagnose", "", "why input or picture stopped, and what fixes it"),
    ("notifications", "", "name the `app`: without it you only get how many each app has. `match`: words in it. `wait`: the next new one, up to `seconds`"),
    ("code", "", "the newest one-time code of `app`, waiting for it. `with` any_age: also one older than 5 minutes; digits: they are shown only after the user's yes"),
    ("notification_action", "", "`id` and `label` exactly as listed"),
    ("notifications_clear", "", "without `confirm` it only counts"),
    ("media", "manage", "`name`: play, pause, next, previous, volume; `level` 0 to 1. What can start or raise the sound needs `confirm`: play, next, previous, more than 0.5"),
    ("apps", "", "`match`: name or bundle ID"),
    ("apps", "apps.wait", "`wait`: until it is installed; with a bundle ID only that app is looked up, with a name the list of all apps is read"),
    ("apps", "apps.with", "`with`: "),
    ("install", "", "a signed .ipa on this PC"),
    ("ask_app", "", "for an app the user blocked (Wallet, Health, Settings, banks, passwords): they are asked, once for a task: name all it needs, with commas; `text`: why"),
    ("note", "", "one line on how `app` works, told to a later agent. No names, numbers or links"),
    ("uninstall", "", "`app`: its bundle ID. Its data goes too"),
    ("files", "", "a folder: without `app` in the photos, with `app` in that app's shared files"),
    ("files", "files.newest", "`newest`, `since` 2026-12-27, `match` *.png"),
    ("pull", "", "from the phone to this PC"),
    ("pull", "pull.confirm", "photos need `confirm`"),
    ("push", "", "from this PC (`path`) to the phone; in DCIM it may not show up in Photos"),
    ("delete", "", "can't be undone"),
    ("log", "", "lines of the next `seconds`, default 5; `app` is the process, `match` words in the line"),
    ("crash", "", "the newest in short"),
    ("crash_pull", "", "`name` from `crashes`, `to` a file on this PC"),
    ("packets", "", "network traffic into a .pcap on this PC"),
    ("record_start", "", "a video, `to` an .mp4 on this PC: only if the user wants one, or motion itself is the question; pictures do for the rest. While it runs, home, open_app, spotlight and the switcher are refused. What the user opens meanwhile is on it: tell them first to press DROP or have you stop it before anything private. `record_stop` can take a few seconds"),
    ("record_start", "record_start.frames", "`frames`: 2 to 6 moments of it in one picture at the end"),
    ("usb_mode", "", "`apple` for iTunes or Apple Devices on this PC: a backup, a sync, a photo import. Switch by yourself when the task needs one of those, and for nothing else. Nothing can control the phone meanwhile, so go back to `control` when it is done. If the answer says that Windows will ask for administrator permission, tell the user, then repeat with `confirm`. While in `apple`, Windows may use the iPhone's internet; that is a setting of Windows, and nothing here turns it on or off"),
    ("sleep", "", "locks it: only the user can unlock it"),
    ("post_notification", "", "a Darwin notification"),
];

/// Words people use for it.
const ALSO: &[(&str, &str)] = &[
    ("pick", "picker wheel date time"),
    ("set_switch", "toggle on off"),
    ("set_slider", "brightness"),
    ("choose", "dropdown menu select"),
    ("answer", "alert dialog popup permission"),
    ("double_tap", "like zoom"),
    ("drag", "move reorder draw rearrange"),
    ("system_menu", "volume lock rotate shake mute control center"),
    ("zoom", "enlarge magnify small"),
    ("read", "text page scroll copy chat"),
    ("go", "navigate settings menu"),
    ("back", "return previous"),
    ("record_start", "video film mp4 movie"),
    ("screenshot", "picture"),
    ("pull", "download copy photo export"),
    ("push", "upload copy import"),
    ("code", "otp sms verification 2fa"),
    ("battery", "charge percent"),
    ("storage", "space free disk"),
    ("info", "model ios version serial battery charge percent storage space free disk orientation turned"),
    ("restart", "reboot"),
    ("log", "console syslog"),
    ("crash", "report"),
    ("usb_mode", "itunes sync backup photos import driver"),
    ("files", "photos documents folder"),
    ("wait_for", "until appears"),
    ("assert", "check verify"),
];

/// The names a list of choices can have.
pub fn system_items() -> Vec<String> {
    let s = schema::of::<SystemMenu>();
    s["enum"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

fn said(on: &str, tool: &str) -> String {
    let mut v: Vec<String> = Vec::new();
    for (_, part, text) in NOTES.iter().filter(|n| n.0 == on) {
        // `media` reads and changes
        if !TABLE.works(part) && *part != tool {
            continue;
        }
        let choices = if text.ends_with("`with`: ") { VERBS.iter().find(|v| v.name == on).map(|v| v.with().join(", ")).unwrap_or_default() } else { String::new() };
        v.push(format!("{text}{choices}"));
    }
    if on == "system_menu" {
        v.push(format!("`item`: {}", system_items().join(", ")));
    }
    v.join(". ")
}

fn line(e: &Entry) -> String {
    let s = said(e.name, e.tool);
    let before = if e.tool == "batch" { String::new() } else { format!("{} ", e.tool) };
    if s.is_empty() { format!("{before}{}", e.usage()) } else { format!("{before}{}: {s}", e.usage()) }
}

pub fn area(name: &str) -> String {
    let mut s = String::from(name);
    let of = || TABLE.entries.iter().filter(|e| e.area == name);
    for e in of().filter(|e| line(e).contains(": ")) {
        let _ = write!(s, "\n{}", line(e));
    }
    // those that explain themselves share a line
    let short: Vec<_> = of().map(line).filter(|l| !l.contains(": ")).collect();
    if !short.is_empty() {
        let _ = write!(s, "\n{}", short.join(" "));
    }
    let end = said_of_area(name);
    if !end.is_empty() {
        let _ = write!(s, "\n{end}");
    }
    s
}

/// `files` and `media` are both an area and an action, whose notes stand in its line.
fn said_of_area(name: &str) -> String {
    if TABLE.entries.iter().any(|e| e.name == name) || !ORDER.areas.contains(&name) { String::new() } else { said(name, "") }
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Reads of their own once, now a part of `info`.
const IN_INFO: [&str; 3] = ["battery", "storage", "orientation"];

/// The tool is no action, so it has no line in the table.
const SCREEN: &str = "screen: `detail` text or elements; with text `boxes` gives positions; with elements `overlay` draws their numbers; `diff`: a frame number, what changed since; `save_template` [x,y,w,h]: keeps it as an `image` to find; `demo`: Apple's demo status bar on or off";

/// Areas and names as asked for; anything else is searched. Never an error.
pub fn help(about: &str) -> String {
    let asked = words(about);
    let areas = TABLE.areas();
    let (mut out, mut rest): (Vec<String>, Vec<&str>) = (Vec::new(), Vec::new());
    let mut whole: Vec<&str> = Vec::new();
    for w in &asked {
        if w == "tested" {
            out.push(proto::tested::text());
        } else if let Some(a) = areas.iter().find(|a| *a == w) {
            whole.push(a);
            out.push(area(a));
        } else {
            rest.push(w);
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    for w in rest {
        let hits: Vec<_> = TABLE.entries.iter().filter(|e| e.name == w).collect();
        if !hits.is_empty() {
            lines.extend(hits.iter().filter(|e| !whole.contains(&e.area)).map(|e| line(e)));
        } else if w == "screen" {
            lines.push(SCREEN.into());
        } else if ["repeat", "loop", "each", "entries"].contains(&w) {
            lines.push(said_of_area("scripts"));
        } else if IN_INFO.contains(&w) && TABLE.find("device", "info").is_some() {
            open.push(w);
        } else if ACTIONS.iter().any(|u| u.name == w) || VERBS.iter().any(|v| v.name == w) || ORDER.areas.contains(&w) {
            lines.push(format!("`{w}` is not in this version."));
        } else {
            // "a" and "to" find everything
            open.extend((w.chars().count() > 2).then_some(w));
        }
    }
    if !open.is_empty() {
        let mut found: Vec<(usize, &Entry)> = TABLE.entries.iter().filter(|e| !whole.contains(&e.area)).map(|e| (score(e, &open), e)).filter(|f| f.0 > 0).collect();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        lines.extend(found.iter().take(5).map(|f| line(f.1)));
    }
    lines.dedup();
    if !lines.is_empty() {
        out.push(lines.join("\n"));
    }
    if out.is_empty() {
        out.push(format!("Nothing found. Areas: {}.", areas.join(", ")));
    }
    out.join("\n\n")
}

fn score(e: &Entry, asked: &[&str]) -> usize {
    let also = ALSO.iter().find(|a| a.0 == e.name).map_or("", |a| a.1);
    let said = words(&said(e.name, e.tool));
    let one = |w: &&str| {
        let near = |x: &str| x == *w || w.len() > 3 && (x.starts_with(*w) || x.len() > 3 && w.starts_with(x));
        if e.name.split('_').any(near) {
            4
        } else if also.split(' ').any(near) {
            3
        } else {
            said.iter().any(|x| near(x)) as usize
        }
    };
    asked.iter().map(one).sum()
}

/// How many letters to change, add or drop.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let here = (last + (x != *y) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            last = std::mem::replace(&mut row[j + 1], here);
        }
    }
    row[b.len()]
}

/// The three names closest to one that doesn't exist.
pub fn closest(tool: &str, name: &str) -> Vec<&'static str> {
    let far = |n: &str| {
        let shared = n.split('_').any(|p| p.len() > 2 && name.split('_').any(|q| p == q));
        let also = ALSO.iter().any(|a| a.0 == n && a.1.split(' ').any(|w| w == name));
        if also { 0 } else if shared { 1 } else { distance(n, name) }
    };
    let mut v: Vec<_> = TABLE.entries.iter().filter(|e| e.tool == tool).map(|e| (far(e.name), distance(e.name, name), e.name)).filter(|(d, _, n)| *d <= 1 || *d * 2 <= n.len()).collect();
    v.sort();
    v.into_iter().map(|x| x.2).take(3).collect()
}

/// For a name that `tool` doesn't have. At most two short sentences.
pub fn no_such(tool: &str, name: &str) -> Error {
    let known = if tool == "batch" { ACTIONS.iter().any(|u| u.name == name && !u.area.is_empty()) } else { VERBS.iter().any(|v| v.tool == tool && v.name == name) };
    if known {
        return Error::not_built(&format!("`{name}`"));
    }
    let name: String = name.chars().take(40).collect();
    let what = if tool == "batch" { "action" } else { "`do`" };
    let mut s = format!("there is no {what} `{name}`");
    if let Some(e) = TABLE.entries.iter().find(|e| e.name == name) {
        let _ = write!(s, " here; `{}` has it: {}", e.tool, e.usage());
    } else {
        let v = closest(tool, &name);
        if !v.is_empty() {
            let _ = write!(s, ". Closest: {}", v.join(", "));
        }
        s += ". `help` lists all";
    }
    Error::new(Code::BadRequest, s)
}

/// The error with the usage of what was asked for behind it, once.
pub fn with_usage(mut e: Error, tool: &str, name: &str) -> Error {
    let Some(entry) = TABLE.find(tool, name) else { return e };
    let mine = entry.usage();
    let theirs = proto::item::Usage::of(name).filter(|_| tool == "batch").map(|u| u.line()).unwrap_or_default();
    if !theirs.is_empty() && e.detail.contains(&theirs) {
        e.detail = e.detail.replace(&theirs, &mine);
    } else if !e.detail.contains(&mine) {
        e.detail = format!("{}. {mine}", e.detail.trim_end_matches('.'));
    }
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_about_something() {
        let known = |n: &str| ORDER.areas.contains(&n) || ACTIONS.iter().any(|u| u.name == n) || VERBS.iter().any(|v| v.name == n);
        for (on, part, _) in NOTES {
            assert!(known(on), "{on}");
            let (name, field) = part.split_once('.').unwrap_or((part, ""));
            assert!(part.is_empty() || known(name) || matches!(*part, "device" | "manage"), "{part}");
            let has = |v: &[&str]| field.is_empty() || v.contains(&field);
            assert!(field.is_empty() || ACTIONS.iter().any(|u| u.name == name && (has(u.takes) || has(u.needs))) || VERBS.iter().any(|v| v.name == name && (has(v.takes) || has(v.needs))), "{part}");
        }
        for (n, _) in ALSO {
            assert!(known(n), "{n}");
        }
    }

    /// The list leaves them out, so whoever asks has to get them: from the area, and what they do.
    #[test]
    fn what_the_list_leaves_out_stands_here() {
        let all: String = TABLE.areas().into_iter().map(area).collect::<Vec<_>>().join("\n");
        for f in crate::tools::RARE.into_iter().filter(|f| TABLE.takes(f)) {
            assert!(all.contains(&format!("`{f}`")), "{f}");
        }
        for f in ["boxes", "overlay", "diff", "save_template", "demo"] {
            assert!(help("screen").contains(&format!("`{f}`")), "{f}");
        }
    }

    #[test]
    fn every_name_has_its_usage_in_one_area() {
        for a in TABLE.areas() {
            let s = area(a);
            assert!(s.len() < 1000 || a == "touch" && s.len() < 2000, "{a}: {}", s.len());
            for e in TABLE.entries.iter().filter(|e| e.area == a) {
                assert!(s.contains(&e.usage()), "{}", e.name);
            }
        }
    }

    #[test]
    fn it_finds_areas_names_and_words() {
        let s = help("files, power");
        assert!(s.starts_with("files\n") && s.contains("\n\npower\n"), "{s}");
        assert!(help("drag").starts_with("drag(target, to_text?, to_at?"));
        // already said by the area
        assert_eq!(help("touch drag").matches("drag(target").count(), 1);
        for (asked, want) in [("how do I reboot it", "restart("), ("free space", "info("), ("battery", "info("), ("storage", "info("), ("orientation", "info("), ("record a video", "record_start("), ("copy a photo to the PC", "pull("), ("verification", "code("), ("volume", "system_menu(")] {
            assert!(help(asked).contains(want), "{asked}: {}", help(asked));
        }
        for asked in ["scripts", "repeat", "loop over all entries"] {
            assert_eq!(help(asked).matches("one entry after the other").count(), 1, "{asked}");
        }
        assert!(help("record a video").lines().count() <= 5);
        for nothing in ["", "zzzz qqqq", "\u{4e2d}"] {
            assert!(help(nothing).contains("Areas: touch"), "{nothing}");
        }
    }

    /// Takes care of itself as parts get built.
    #[test]
    fn it_says_what_was_tested() {
        let t = help("tested");
        assert!(t == proto::tested::text() && t.contains("Never tried") && t.contains("iPhone 14 Plus"));
    }

    #[test]
    fn what_is_not_built_is_said_so() {
        for u in ACTIONS.iter().filter(|u| !u.built && !u.area.is_empty()) {
            assert!(help(u.name).contains("not in this version"), "{}", u.name);
            assert!(no_such("batch", u.name).detail.contains("not built yet"));
            assert!(!help(&TABLE.areas().join(" ")).contains(&format!("\n{}(", u.name)), "{}", u.name);
        }
    }

    #[test]
    fn wrong_names_get_the_right_ones() {
        let s = |t: &str, n: &str| no_such(t, n).detail;
        assert!(s("batch", "press_home").contains("Closest: press, home"), "{}", s("batch", "press_home"));
        assert!(s("batch", "tapp").contains("tap"));
        assert!(s("manage", "reboot").contains("restart"));
        assert!(s("batch", "restart").contains("`manage` has it: restart(confirm)"));
        assert!(s("device", "tap").contains("`batch` has it"));
        let long = s("batch", &"x".repeat(500));
        assert!(long.contains("`help` lists all") && long.len() < 120, "{long}");
        for e in &TABLE.entries {
            for t in ["batch", "device", "manage"] {
                assert!(s(t, &format!("{}x", e.name)).len() < 160);
            }
        }
    }
}
