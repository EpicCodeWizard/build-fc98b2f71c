//! The MCP server on stdin and stdout with a simulated phone behind it, for client scripts and for faults that a real
//! phone shows only now and then. One process is one start of the observer. Everything random comes from the seed.
//!
//! `SIM_SEED` picks the phone and its faults, `SIM_START` counts restarts of the same run, `SIM_ROUGH=0` turns the faults
//! off, `SIM_EVENTS` adds what a user or the world does in the middle of a task, as events per minute (locked, unplugged
//! for a while, Bluetooth gone for a while), `SIM_SPREAD` says how far the wheel may be off its table (0.4: 40%). `SIM_SHORT` how much every burst falls
//! short of it, `SIM_HOME_SEARCHES=1` lets a swipe down on the Home Screen open Spotlight, `SIM_WHEEL_SEARCHES=1` the wheel, too. `SIM_OPENS_LATE=1.1` brings it in so many seconds late, `SIM_OPENS_HALF=1` only halfway, with the names of the apps still in view (`Half` among the places). `SIM_SCATTER` how much one burst differs from the next. `SIM_REPORT` names a file that gets one
//! line about what happened to the phone. `SIM_PRIVATE_TITLE=1` puts a private line of Spotlight where a page has its title. `SIM_PLACES=1` is for `leak.py`: every answer also has the places the phone was in during the call and the
//! observer's own answer before it is put into words, the methods `hand`, `private_film`, `set`, `beside` and `restart`, and what the tool list doesn't offer yet can be called too. `SIM_LOCK_NOTE` is a notification on its lock screen and in its notification centre.
//! With `SIM_FILM=1` a recording is a real file, at 1/8 size, and
//! screens have a black square of 40 points at the right edge: Spotlight, the app switcher, the lock screen and the notification centre from 0.3 of the height, the Home
//! Screen from 0.5, a question from 0.7. Of a tall screen the video lacks the lowest part. `eyes/examples/film.rs` takes the file apart.

#[path = "../tests/common/mod.rs"]
mod common;
#[path = "../tests/common/filmed.rs"]
mod filmed;

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use common::{client, pc};
use observer::blocked::Blocked;
use observer::knowledge::Notes;
use observer::{Config, Observer};
use pipe::Service;
use serde_json::{Value, json};
use testkit::{Model, Place, Popup, Rng, Rough, Sim};

fn var(name: &str, or: f64) -> f64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or)
}

fn trust() -> Popup {
    Popup::new("Trust This Computer?", "Your settings and data will be accessible from this computer.", &["Trust", "Don't Trust"])
}

/// Halfway open the simulator still calls it the Home Screen.
fn place(u: &testkit::Ui) -> String {
    if u.half_open { "Half".into() } else { format!("{:?}", u.place) }
}

/// Says from when to when each of them showed, in seconds of the film.
fn film_private(sim: &Sim, camera: &Option<Arc<dyn phone::Eyes>>, to: &str) -> Value {
    let Some(camera) = camera else { return json!({ "known": false }) };
    let app = || sim.ui(|u| u.go(Place::App("Settings".into())));
    let wait = || std::thread::sleep(Duration::from_millis(700));
    // nobody has asked the phone for a picture yet
    if let Err(e) = camera.wake() {
        return json!({ "known": true, "error": e.detail });
    }
    app();
    wait();
    if let Err(e) = camera.record(std::path::Path::new(to), phone::Order::default()) {
        return json!({ "known": true, "error": e.detail });
    }
    wait();
    let mut shown = Vec::new();
    for name in ["Spotlight", "Switcher", "NotificationCenter", "Lock", "question"] {
        let from = camera.recording();
        sim.ui(|u| match name {
            "Spotlight" => u.spotlight(),
            "Switcher" => u.switcher(),
            "NotificationCenter" => u.go(Place::NotificationCenter),
            "Lock" => u.lock(),
            _ => u.popup = Some(trust()),
        });
        wait();
        shown.push(json!([name, from, camera.recording()]));
        sim.ui(|u| {
            u.popup = None;
            u.unlock();
        });
        app();
        wait();
    }
    match camera.record_end() {
        Ok(_) => json!({ "known": true, "shown": shown }),
        Err(e) => json!({ "known": true, "error": e.detail }),
    }
}

fn main() {
    let (seed, start, spread) = (var("SIM_SEED", 1.0) as u64, var("SIM_START", 0.0) as u64, var("SIM_SPREAD", 0.4));
    let rough = var("SIM_ROUGH", 1.0);
    // the phone stays the same over restarts, its moods do not
    let mut phone = Rng::new(seed);
    let mut rng = Rng::new(seed * 1000 + start);
    let model = Model::ALL[(phone.bits() % 3) as usize];
    let sim = Sim::new(testkit::Config { model, ..Default::default() });
    let gains: Vec<f64> = (0..input::Tuning::default().bursts.len()).map(|_| (1.0 - var("SIM_SHORT", 0.0)) * phone.between(1.0 - spread, 1.0 + spread)).collect();
    let snaps = if phone.chance(0.7) { 52.0 } else { 0.0 };
    let back = phone.chance(0.8);
    let (dark, large, garbles, numb) = (phone.chance(0.5), [1.0, 1.0, 1.2, 1.35][(phone.bits() % 4) as usize], phone.chance(0.08), phone.chance(0.5));
    let pc = pc(vec![sim.clone()]);
    if var("SIM_FILM", 0.0) > 0.0 {
        sim.ui(|u| (u.marked, u.home_searches) = (true, true));
        *pc.camera.lock().unwrap() = Some(filmed::Filmed::eyes(&sim, Duration::ZERO, Duration::ZERO));
    }
    let even = |v: f32| (v * model.scale) as u32 & !1;
    // as the setup finds it out
    pc.kept.lock().unwrap().entry(sim.config().udid.clone()).or_default().button = Some(([(model.w - 62.0) / model.w, (model.h - 240.0) / model.h, 54.0 / model.w, 54.0 / model.h], (even(model.w), even(model.h))));
    let dead = Arc::new(AtomicU32::new(0));
    sim.ui(|u| {
        u.stack = [vec!["InputProbe"], vec!["InputProbe", "2Scr"], vec!["InputProbe", "4Txt"], vec!["Calendar"]][(rng.bits() % 4) as usize].clone();
        u.home_searches = var("SIM_HOME_SEARCHES", 0.0) > 0.0;
        u.private_title = var("SIM_PRIVATE_TITLE", 0.0) > 0.0;
        u.lock_note = std::env::var("SIM_LOCK_NOTE").ok();
        (u.wheel_searches, u.opens_late, u.opens_half) = (var("SIM_WHEEL_SEARCHES", 0.0) > 0.0, var("SIM_OPENS_LATE", 0.0), var("SIM_OPENS_HALF", 0.0) > 0.0);
        if rough > 0.0 {
            // what a Home Screen can be like
            u.glints = true;
            (u.badges, u.second_hand, u.wallpaper_moves, u.page_two) = (rng.chance(0.5), rng.chance(0.5), rng.chance(0.3), rng.chance(0.3));
        }
        if rough > 0.0 {
            (u.dark, u.text_scale, u.garbles, u.numb) = (dark, large, garbles, numb);
            u.title_snaps = snaps;
            u.home_to_spotlight = back;
        }
    });
    if rough > 0.0 {
        if Rng::new(seed ^ 0x5317E).chance(0.08) {
            sim.only_the_swipe();
        }
        // where a start finds the phone
        match rng.bits() % 4 {
            0 => sim.ui(|u| u.home()),
            1 => sim.ui(|u| {
                u.home();
                u.spotlight();
            }),
            _ => {}
        }
        sim.rough(Rough { rng: Rng::new(rng.bits()), late: 0.05 * rough, lost: 0.01 * rough, merged: 0.05 * rough, gains, scatter: var("SIM_SCATTER", 0.02) });
        // whether a new connection clears the Trust question, which the observer tries once by itself
        pc.clears.store(rng.chance(0.75), Relaxed);
        pc.cure_ms.store(rng.between(500.0, 2600.0) as u32, Relaxed);
        if rng.chance(0.15 * rough) {
            sim.take_mice(false);
            dead.fetch_add(1, Relaxed);
        }
        if rng.chance(if start == 0 { 0.3 } else { 0.25 }) {
            sim.ui(|u| u.popup = Some(trust()));
        }
        // capture starts, and the phone leaves USB for a moment
        if rng.chance(0.7) {
            let pc = pc.clone();
            let (after, gone) = (rng.between(0.1, 1.5), rng.between(1.0, 1.6));
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(after));
                pc.gap.store(true, Relaxed);
                pc.change(0, |p| p.on_usb = false);
                std::thread::sleep(Duration::from_secs_f64(gone));
                pc.change(0, |p| p.on_usb = true);
                pc.gap.store(false, Relaxed);
            });
        }
        let (sim, mut rng, dead) = (sim.clone(), Rng::new(rng.bits()), dead.clone());
        std::thread::spawn(move || {
            let mut place = sim.ui(|u| u.place.clone());
            loop {
                std::thread::sleep(Duration::from_millis(100));
                // about once in four minutes, whatever is going on
                if rng.chance(0.1 / 240.0 * rough) {
                    sim.ui(|u| u.popup = Some(trust()));
                }
                let now = sim.ui(|u| {
                    u.title_snaps = if matches!(u.place, testkit::Place::App(_)) { snaps } else { 0.0 };
                    u.snaps_after = 0.3;
                    u.place.clone()
                });
                if now != place {
                    place = now;
                    let (late, slow) = (if rng.chance(0.3) { rng.between(0.1, 0.5) } else { 0.0 }, rng.between(0.03, 0.3));
                    sim.ui(|u| (u.stale_results, u.pause) = (late, slow));
                    // seen after other apps were in front
                    if rng.chance(0.02 * rough) {
                        sim.take_mice(false);
                        dead.fetch_add(1, Relaxed);
                    }
                }
            }
        });
    }
    let (events, seen) = (var("SIM_EVENTS", 0.0), Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new())));
    if events > 0.0 {
        let (sim, pc, seen, mut rng) = (sim.clone(), pc.clone(), seen.clone(), Rng::new(seed * 77 + start));
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if !rng.chance(events / 600.0) {
                    continue;
                }
                let secs = Duration::from_secs_f64(rng.between(2.0, 9.0));
                match rng.bits() % 3 {
                    0 => {
                        seen.lock().unwrap().push("locked");
                        sim.fault(testkit::Fault::Lock);
                        std::thread::sleep(secs);
                        sim.ui(|u| u.unlock());
                    }
                    1 => {
                        // the picture goes with the cable
                        seen.lock().unwrap().push("unplugged");
                        pc.change(0, |p| p.on_usb = false);
                        sim.fault(testkit::Fault::VideoLost);
                        std::thread::sleep(secs);
                        sim.heal();
                        pc.change(0, |p| p.on_usb = true);
                    }
                    _ => {
                        seen.lock().unwrap().push("no bluetooth");
                        sim.fault(testkit::Fault::BluetoothLost);
                        std::thread::sleep(secs);
                        sim.heal();
                    }
                }
            }
        });
    }
    let places = Arc::new(std::sync::Mutex::new(vec![sim.ui(|u| place(u))]));
    let tells = var("SIM_PLACES", 0.0) > 0.0;
    if tells {
        let (sim, places) = (sim.clone(), places.clone());
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(5));
                let now = sim.ui(|u| place(u));
                let mut v = places.lock().unwrap();
                if v.last() != Some(&now) {
                    v.push(now);
                }
            }
        });
    }
    // nothing blocked, and nothing of this PC's user
    let mut obs = Arc::new(Observer::new(pc.clone(), Config { blocked: Blocked::none(), notes: Notes::none(), ..Config::default() }));
    let me = client(1, "live-test");
    let stdin = std::io::stdin();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let Ok(q) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = q.get("id") else { continue };
        let mut body = Value::Null;
        let result = match q["method"].as_str() {
            Some("set") if tells => json!({ "known": q["params"].as_object().is_some_and(|o| o.iter().all(|(k, v)| set(&sim, k, v))) }),
            // looks beside a batch: `call` begins after so many ms, and `look` is asked `times` times meanwhile
            Some("beside") if tells => {
                let p = &q["params"];
                let all = std::thread::scope(|s| {
                    let t = s.spawn(|| {
                        std::thread::sleep(Duration::from_millis(p["after_ms"].as_u64().unwrap_or(0)));
                        ask(&obs, &me, &p["call"], true).1
                    });
                    let mut v: Vec<_> = (0..p["times"].as_u64().unwrap_or(1)).map(|_| ask(&obs, &me, &p["look"], true)).collect();
                    v.push(("batch", t.join().unwrap()));
                    v
                });
                json!({ "results": all.into_iter().map(|(name, r)| serde_json::to_value(mcp::render::result(name, r)).unwrap_or_default()).collect::<Vec<_>>() })
            }
            // the program is ended in the middle of a call, and another one starts with the same phone
            Some("restart") if tells => {
                let p = &q["params"];
                std::thread::scope(|s| {
                    let t = s.spawn(|| ask(&obs, &me, &p["call"], true).1.is_ok());
                    std::thread::sleep(Duration::from_millis(p["after_ms"].as_u64().unwrap_or(0)));
                    obs.stopping();
                    let _ = t.join();
                });
                std::thread::sleep(Duration::from_millis(800));
                obs.retire();
                obs = Arc::new(Observer::new(pc.clone(), Config { blocked: Blocked::none(), notes: Notes::none(), ..Config::default() }));
                json!({ "known": true })
            }
            Some("initialize") => json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": { "name": "simphone", "version": "0" } }),
            Some("tools/call") => {
                let (name, r) = ask(&obs, &me, &q["params"], tells);
                body = r.as_ref().map_or_else(|e| json!(e), |a| a.body.clone());
                serde_json::to_value(mcp::render::result(name, r)).unwrap_or_default()
            }
            // A film of each private screen, one after the other, that the observer has no part in: nothing is cut out of it.
            // Whoever looks for these screens on a recording has to find them here first
            Some("private_film") => film_private(&sim, &*pc.camera.lock().unwrap(), q["params"]["to"].as_str().unwrap_or_default()),
            // what the user's hand does, or the app itself, and no input of ours: {"does": .., "after_ms": ..}
            Some("hand") => {
                let (does, after) = (q["params"]["does"].as_str().unwrap_or_default().to_owned(), q["params"]["after_ms"].as_u64().unwrap_or(0));
                let known = ["home", "app_ends", "spotlight", "switcher", "notifications", "question", "lock", "unlock", "cannot_be_asked"].contains(&does.as_str());
                let sim = sim.clone();
                let act = move || {
                    std::thread::sleep(Duration::from_millis(after));
                    sim.ui(|u| match does.as_str() {
                        // into the search that was open before is a case of its own: "spotlight"
                        "home" | "app_ends" => {
                            u.home_to_spotlight = false;
                            u.home();
                        }
                        "spotlight" => u.spotlight(),
                        "switcher" => u.switcher(),
                        "notifications" => u.go(Place::NotificationCenter),
                        "question" => u.popup = Some(trust()),
                        "lock" => {
                            u.lock_note = std::env::var("SIM_LOCK_NOTE").ok();
                            u.lock();
                        }
                        "unlock" => u.unlock(),
                        "cannot_be_asked" => u.says_locked = Some(None),
                        _ => {}
                    });
                };
                // at once means before the next call
                if after == 0 { act() } else { drop(std::thread::spawn(act)) }
                json!({ "known": known })
            }
            _ => json!({}),
        };
        let mut out = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        if tells {
            // the last one is where the next call begins
            std::thread::sleep(Duration::from_millis(15));
            let mut v = places.lock().unwrap();
            let last = v.last().cloned();
            out["body"] = body;
            out["touches"] = json!(sim.ui(|u| u.touches));
            out["question"] = json!(sim.ui(|u| u.popup.is_some()));
            out["places"] = json!(std::mem::replace(&mut *v, last.into_iter().collect()));
        }
        println!("{out}");
        let _ = std::io::stdout().flush();
    }
    if let Ok(to) = std::env::var("SIM_REPORT") {
        let renewed = pc.done.lock().unwrap().iter().filter(|d| *d == "advertising").count();
        let l = sim.ui(|u| json!({ "seed": seed, "start": start, "model": model.h, "dark": dark, "text": large, "garbles": garbles, "answered": u.answered, "switched": u.on.iter().collect::<Vec<_>>(), "mice_lost": dead.load(Relaxed), "renewed": renewed, "touches": u.touches, "question": u.popup.is_some(), "events": seen.lock().unwrap().clone() }));
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(to) {
            let _ = writeln!(f, "{l}");
        }
    }
    std::process::exit(0);
}

/// One call: `{"name": .., "arguments": ..}`.
fn ask<'a>(obs: &Observer, me: &pipe::Client, q: &'a Value, tells: bool) -> (&'a str, proto::Result<pipe::Answer>) {
    let name = q["name"].as_str().unwrap_or_default();
    let args = q["arguments"].as_object().cloned();
    let made = if tells { direct(name, args.as_ref()) } else { None };
    // the steps as agents write them in the next version
    let flat = |a: &serde_json::Map<String, Value>| -> proto::Result<proto::wire::Call> {
        let actions = a.get("actions").and_then(Value::as_array).cloned().unwrap_or_default();
        let actions = actions.into_iter().map(proto::item::action).collect::<proto::Result<Vec<_>>>()?;
        let observe = a.get("observe").and_then(|o| serde_json::from_value(o.clone()).ok());
        Ok(proto::wire::Call::Batch(proto::BatchArgs { actions, observe, ..Default::default() }))
    };
    let call = || if name == "batch" { args.as_ref().map(flat) } else { mcp::tools::call(name, args) };
    let r = match made.or_else(call) {
        Some(Ok(c)) => obs.call(me, c, &|_, _, _| {}, &|| false),
        Some(Err(e)) => Err(e),
        None => Err(phone_error(name)),
    };
    (name, r)
}

/// What a phone can be like, for `leak.py`. False: not known here.
fn set(sim: &Sim, what: &str, v: &Value) -> bool {
    let (on, n, t) = (v.as_bool().unwrap_or(false), v.as_f64().unwrap_or(0.0), v.as_str().unwrap_or_default().to_owned());
    match what {
        "suggests" => sim.ui(|u| u.suggests = on),
        "dead_home" => sim.ui(|u| u.dead_home = on),
        "no_cmd_h" => sim.ui(|u| u.no_cmd_h = on),
        "slow_facts" => sim.ui(|u| u.slow_facts = n),
        "probe" => sim.ui(|u| u.show_probe("2Scr")),
        // a page with a field for a one-time code, and the notification that has it. Nobody ever reads it from a picture
        "code" => {
            sim.ui(|u| {
                let mut l = testkit::Lab::open("code 1");
                l.secret = t.clone();
                l.labels_in_front();
                u.assistive = true;
                u.show(l);
            });
            let message = format!("Your code is {t}");
            sim.notify(proto::Notification { id: 7, app_id: "com.test.garden".into(), app: "Garden".into(), title: "Orchard".into(), subtitle: String::new(), message, date: String::new(), category: "other".into(), pre_existing: false, positive: None, negative: None });
        }
        "unread" => {
            sim.never_read(&t);
            // a new picture, as what was read is remembered with the old one
            sim.ui(|u| u.page::<testkit::Lab>().focus = None);
        }
        _ => return false,
    }
    true
}

fn phone_error(name: &str) -> proto::Error {
    proto::Error::new(proto::Code::BadRequest, format!("no tool {name}"))
}

/// Actions with the shared field names, and any other call as it crosses the pipe (`{"tool": "device", "args": {..}}`, by the
/// name `pipe`): the engine may have more than the tool list of this state.
fn direct(name: &str, args: Option<&serde_json::Map<String, Value>>) -> Option<proto::Result<proto::wire::Call>> {
    let bad = |e: String| proto::Error::new(proto::Code::BadRequest, e);
    let mut o = args?.clone();
    if name == "pipe" {
        return Some(serde_json::from_value(o.into()).map_err(|e| bad(e.to_string())));
    }
    let list = match name {
        "act" => {
            let observe = o.remove("observe");
            let v = vec![Value::Object(std::mem::take(&mut o))];
            o.extend(observe.map(|v| ("observe".to_owned(), v)));
            v
        }
        "batch" => o.remove("actions")?.as_array()?.clone(),
        _ => return None,
    };
    let actions = list.into_iter().enumerate().map(|(i, a)| proto::item::action(a).map_err(|e| bad(format!("action {i}: {}", e.detail)))).collect::<proto::Result<Vec<_>>>();
    Some(actions.and_then(|actions| {
        let a: proto::BatchArgs = serde_json::from_value(o.into()).map_err(|e| bad(e.to_string()))?;
        Ok(proto::wire::Call::Batch(proto::BatchArgs { actions, ..a }))
    }))
}
