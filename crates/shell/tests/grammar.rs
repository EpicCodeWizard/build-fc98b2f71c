//! What people type, and the call it becomes: always the one that the tools make of the same thing.

use mcp::tools;
use proto::wire::Call;
use serde_json::{Value, json};
use shell::grammar::{What, read, split};
use shell::run::call_of;

fn args(line: &str) -> (String, Value) {
    let v = read(line).unwrap_or_else(|e| panic!("{line}: {}", e.why));
    assert_eq!(v.len(), 1, "{line}");
    match &v[0].what {
        What::Call { name, args, .. } => (name.to_string(), args.clone().into()),
        w => panic!("{line}: {w:?}"),
    }
}

fn why(line: &str) -> String {
    match read(line) {
        Ok(v) => panic!("{line} was taken: {v:?}"),
        Err(e) => {
            assert!(line.get(e.at.clone()).is_some(), "{line}: {:?}", e.at);
            e.why
        }
    }
}

#[test]
fn as_people_write_it() {
    for (line, name, want) in [
        ("open Notes", "open_app", json!({ "name": "Notes" })),
        ("open App Store", "open_app", json!({ "name": "App Store" })),
        ("open app Notes", "open_app", json!({ "name": "Notes" })),
        ("Open Input Probe", "open_app", json!({ "name": "Input Probe" })),
        ("open \"Notes\" fresh", "open_app", json!({ "name": "Notes", "fresh": true })),
        ("open https://example.com/a?b=c", "open_url", json!({ "url": "https://example.com/a?b=c" })),
        ("close Notes", "close_app", json!({ "name": "Notes" })),
        ("tap \"New Note\"", "tap", json!({ "text": "New Note" })),
        ("tap 'New Note'", "tap", json!({ "text": "New Note" })),
        ("tap “New Note”", "tap", json!({ "text": "New Note" })),
        ("tap „Neue Notiz“", "tap", json!({ "text": "Neue Notiz" })),
        ("tap New Note", "tap", json!({ "text": "New Note" })),
        ("tap Don't Allow", "tap", json!({ "text": "Don't Allow" })),
        ("tap 'Don't Allow'", "tap", json!({ "text": "Don't Allow" })),
        ("tap 100 200", "tap", json!({ "at": [100, 200] })),
        ("tap 100,200", "tap", json!({ "at": [100, 200] })),
        ("tap [100, 200]", "tap", json!({ "at": [100, 200] })),
        ("tap 5", "tap", json!({ "text": "5" })),
        ("tap \"100,200\"", "tap", json!({ "text": "100,200" })),
        ("tap Edit nth=2", "tap", json!({ "text": "Edit", "nth": 2 })),
        ("tap element=3", "tap", json!({ "element": 3 })),
        ("double tap Photo", "double_tap", json!({ "text": "Photo" })),
        ("type hello there", "type", json!({ "text": "hello there" })),
        ("type hello   there, you", "type", json!({ "text": "hello   there, you" })),
        ("type Grüße aus Köln 😀👩‍👧", "type", json!({ "text": "Grüße aus Köln 😀👩‍👧" })),
        ("type 2+2=4", "type", json!({ "text": "2+2=4" })),
        ("type x=5", "type", json!({ "text": "x=5" })),
        ("type \"a; b\" into=\"First name\" submit=yes", "type", json!({ "text": "a; b", "into": "First name", "submit": true })),
        ("type into=City \"New York\"", "type", json!({ "text": "New York", "into": "City" })),
        ("type \"\" into=City replace=on", "type", json!({ "text": "", "into": "City", "replace": true })),
        ("scroll down", "scroll", json!({ "direction": "down" })),
        ("scroll down 2", "scroll", json!({ "direction": "down", "amount": 2 })),
        ("scroll to end", "scroll", json!({ "to": "end" })),
        ("scroll to Privacy & Security", "scroll_to", json!({ "text": "Privacy & Security" })),
        ("swipe left Milk", "swipe", json!({ "direction": "left", "text": "Milk" })),
        ("wait for \"Done\"", "wait_for", json!({ "text": "Done" })),
        ("wait for Done timeout_ms=30s", "wait_for", json!({ "text": "Done", "timeout_ms": 30000 })),
        ("wait_for any=Paid,Declined", "wait_for", json!({ "any": ["Paid", "Declined"] })),
        ("wait 2s", "wait", json!({ "ms": 2000 })),
        ("wait 500", "wait", json!({ "ms": 500 })),
        ("key cmd+a 3", "key", json!({ "keys": "cmd+a", "times": 3 })),
        ("go General > About", "go", json!({ "path": ["General", "About"] })),
        ("go \"General\" \"About\"", "go", json!({ "path": ["General", "About"] })),
        ("back 2", "back", json!({ "times": 2 })),
        ("go back", "back", json!({})),
        ("home", "home", json!({})),
        ("set switch Wi-Fi on", "set_switch", json!({ "text": "Wi-Fi", "on": true })),
        ("set_slider Volume 70%", "set_slider", json!({ "text": "Volume", "share": 70 })),
        ("drag Milk to Shopping List", "drag", json!({ "text": "Milk", "to_text": "Shopping List" })),
        ("drag 10,20 to 30,40", "drag", json!({ "at": [10, 20], "to_at": [30, 40] })),
        ("choose \"Sort by\" Date", "choose", json!({ "text": "Sort by", "item": "Date" })),
        ("pick 100,200 7", "pick", json!({ "at": [100, 200], "value": "7" })),
        ("reveal Milk right", "reveal", json!({ "text": "Milk", "side": "right" })),
        ("system menu volume up", "system_menu", json!({ "item": "volume_up" })),
        ("answer Not Now", "answer", json!({ "text": "Not Now" })),
        ("zoom 0,100,300,200", "zoom", json!({ "region": [0, 100, 300, 200] })),
        ("info with=battery,ids", "info", json!({ "with": ["battery", "ids"] })),
        ("notifications Messages limit=3", "notifications", json!({ "app": "Messages", "limit": 3 })),
        ("log seconds=1m", "log", json!({ "seconds": 60 })),
        ("pull /DCIM/100APPLE/IMG 1.JPG to D:\\new folder\\a.jpg", "pull", json!({ "path": "/DCIM/100APPLE/IMG 1.JPG", "to": "D:\\new folder\\a.jpg" })),
        ("screen", "screen", json!({})),
        ("screen elements", "screen", json!({ "detail": "elements" })),
        ("picture", "screen", json!({ "detail": "image", "save_to": "" })),
        ("picture D:\\my files\\a.jpg", "screen", json!({ "detail": "image", "save_to": "D:\\my files\\a.jpg" })),
        ("setup repair", "setup", json!({ "action": "repair" })),
    ] {
        assert_eq!(args(line), (name.to_string(), want), "{line}");
    }
}

#[test]
fn both_forms_are_the_same_call() {
    for (a, b) in [
        ("open Notes", "open_app(\"Notes\")"),
        ("tap \"New Note\"", "tap_text(\"New Note\")"),
        ("type hello from the shell", "type_text(\"hello from the shell\")"),
        ("type \"it's \\ here\" into=Name", "type('it\\'s \\\\ here', into=\"Name\")"),
        ("scroll down 0.5", "scroll(\"down\", 0.5)"),
        ("scroll down", "scroll(down)"),
        ("wait for Done", "wait_for(\"Done\")"),
        ("tap 100 200", "tap(100, 200)"),
        ("tap 100 200", "tap([100, 200])"),
        ("tap Edit nth=2 near=Milk", "tap(\"Edit\", nth=2, near='Milk')"),
        ("open Notes fresh=yes", "open_app(name=\"Notes\", fresh=True)"),
        ("go General > About", "go([\"General\", \"About\"])"),
        ("go General > About", "go(\"General\", \"About\")"),
        ("wait_for any=Paid,Declined", "wait_for(any=[\"Paid\", \"Declined\"])"),
        ("pull /a to D:\\new\\b.jpg", "pull(\"/a\", \"D:\\new\\b.jpg\")"),
        ("home", "home()"),
        ("tap Edit expect=Done", "tap(\"Edit\", expect=\"Done\", optional=None)"),
        ("screen", "screen()"),
    ] {
        let call = |l: &str| serde_json::to_value(call_of(&read(l).unwrap_or_else(|e| panic!("{l}: {}", e.why)), None).unwrap_or_else(|e| panic!("{l}: {}", e.detail)).0).unwrap();
        assert_eq!(call(a), call(b), "{a} | {b}");
    }
    let Call::Batch(b) = call_of(&read("home expect=(x)").unwrap(), None).unwrap().0 else { panic!() };
    assert_eq!(b.actions[0].expect.as_ref().unwrap().text.as_deref(), Some("(x)"));
    let c = read("wait_for(\"Done\", until={\"text\": \"x\"})").unwrap_err().why;
    assert!(c.contains("no `until`"), "{c}");
}

/// The same line through the tools: nothing here has a meaning of its own.
#[test]
fn it_is_what_an_agent_would_send() {
    let (c, _) = call_of(&read("type Rome into=City submit=yes").unwrap(), None).unwrap();
    let want = tools::call("batch", json!({ "actions": [{ "do": "type", "text": "Rome", "into": "City", "submit": true }], "observe": "none" }).as_object().cloned()).unwrap().unwrap();
    assert_eq!(serde_json::to_value(c).unwrap(), serde_json::to_value(want).unwrap());
}

/// Whatever the tables have can be written, and what isn't built is no command.
#[test]
fn every_command_of_the_tables_can_be_typed() {
    for c in shell::words::COMMANDS.iter() {
        assert!(shell::words::is_word(c.name), "{}", c.name);
        assert!(!c.usage().contains("  "), "{}", c.usage());
    }
    for u in proto::item::ACTIONS.iter().filter(|u| !u.built) {
        assert!(why(u.name).contains("no command"), "{}", u.name);
    }
}

#[test]
fn lines_and_semicolons() {
    let parts = |s: &'static str| split(s).into_iter().map(|r| &s[r]).collect::<Vec<_>>();
    assert_eq!(parts("open Notes; tap 'New; Note' ;; home\r\n# remark; home\n  back\n"), ["open Notes", "tap 'New; Note'", "home", "back"]);
    assert_eq!(parts("tap(\"a;b\",\n  nth=2)\nhome"), ["tap(\"a;b\",\n  nth=2)", "home"]);
    // an apostrophe in a word opens nothing
    assert_eq!(parts("type don't; home"), ["type don't", "home"]);
    assert_eq!(parts("type issue #5"), ["type issue #5"]);
    let v = read("open Notes; tap 'New Note'").unwrap();
    assert_eq!(v.iter().map(|s| &*s.line).collect::<Vec<_>>(), ["open Notes", "tap 'New Note'"]);
    assert!(read("  \n# only a remark\n").unwrap().is_empty());
}

#[test]
fn exit_ends_the_line_and_not_what_stands_before_it() {
    use shell::grammar::up_to_exit;
    for (line, before, leaves) in [("home; back; exit; tap Edit", 2, true), ("exit", 0, true), ("quit; home", 0, true), ("home", 1, false), ("help tap; exit", 1, true)] {
        let v = read(line).unwrap();
        let (now, over) = up_to_exit(&v);
        assert_eq!((now.len(), over), (before, leaves), "{line}");
    }
}

#[test]
fn mistakes_say_what_was_meant() {
    for (line, says) in [
        ("tapp Edit", "Did you mean tap"),
        ("opne Notes", "Did you mean open"),
        ("screenshoot", "screenshot"),
        ("New Note", "no command `New`"),
        ("type hello sumbit=yes", "Did you mean `submit`"),
        ("tap(\"Edit\", nht=2)", "Did you mean `nth`"),
        ("scroll sideways", "up, down, left, right"),
        ("tap \"Edit", "never closed"),
        ("tap(\"Edit\"", ") is missing"),
        ("tap(\"Edit\") x", "behind the )"),
        ("tap \"New\" Note", "quotes"),
        ("type \"hello\" world", "quotes"),
        ("choose Sort by Date", "quotes"),
        ("tap", "needs more: tap <label or x y>"),
        ("open", "open_app <name>"),
        ("wait 2", "`wait 2s`"),
        ("set_switch Wi-Fi maybe", "on or off"),
        ("tap Edit nth=two", "a number"),
        ("print([o[\"text\"] for o in screen()][:10])", "Python"),
        ("for x in y", "Python"),
        ("tap(nth=2, \"Edit\")", "before"),
        ("open Notes; hello", "no command `hello`"),
    ] {
        let e = why(line);
        assert!(e.contains(says), "{line}: {e}");
    }
    // what the tools refuse comes with our usage
    let e = call_of(&read("tap nth=2").unwrap(), None).unwrap_err().detail;
    assert!(e.contains("Usage: tap <label or x y>") && !e.contains("tap(target"), "{e}");
}

/// Whatever is typed, it answers and doesn't fall over.
#[test]
fn nothing_typed_makes_it_panic() {
    let bits = ["tap", " ", "\"", "'", "(", ")", "[", "]", "{", "}", ",", ";", "=", ":", "\\", "ü", "😀", "„", "“", "’", "\n", "5", "-", "#", "to", "type", "drag", "into", ">", "go", "\t", "scroll", "open"];
    let mut seed = 7u64;
    for _ in 0..15_000 {
        let mut s = String::new();
        for _ in 0..8 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s += bits[(seed >> 33) as usize % bits.len()];
        }
        if let Err(e) = read(&s) {
            assert!(s.get(e.at.clone()).is_some(), "{s:?} {:?}", e.at);
        }
        shell::complete::hint(&s, &Default::default());
    }
}
