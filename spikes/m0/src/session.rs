//! `m0 session`: capture, services and Bluetooth held open, driven by lines on stdin.

use std::io::BufRead;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bt::hid::PointerMap;
use capture::options::Options;

use crate::hid::Hid;
use crate::screen::{pct, Screen};
use crate::services::{Load, Muxd};
use crate::{out_dir, say, vision};

pub const HELP: &str = "\
session commands (positions are fractions of the screen, 0 to 1):
  shot [NAME]          save the current frame to m0-out/NAME.jpg
  page                 open the tap test page in Safari by keyboard
  probe                find how the pointer's axes lie on the picture
  grid [N]             0.1: N taps (50) on a grid over the test page, measured from the video
  ptr                  0.5: is the pointer visible, how big, how long it glides
  tap X Y | at X Y | down | up | rel DX DY | wheel N | settle MS
  drag X1 Y1 X2 Y2 MS [HOLD_MS]
  key CHORD | type TEXT | consumer HEX | globe KEY | chordms MS | raw MS M:U... | click BUTTONS X Y
  uni MS TEXT          characters by HID Unicode, one unit per MS; \\n, \\t, \\\\ and \\u{HEX} in TEXT. Needs M0_UNICODE=apart or =keyboard
                       set before the start. Only for the text page of InputProbe
  ancs                 0.3: subscribe to notifications (counts events, prints no content)
  busy SECS            scroll continuously: decode under load
  soak MIN [NUDGE_S]   0.4: capture and services together, pointer nudged every NUDGE_S (20, 0 = never)
  stats | wait MS | quit";

/// Points per pixel of the frame: 3 on the iPhone 14 Plus.
const SCALE: f64 = 3.0;
const LIMIT_PT: f64 = 8.0;

/// A yellow page with a 60 pt square that jumps to each touch, magenta and green in turn.
const PAGE: &str = "data:text/html,<meta%20name=viewport%20content='width=device-width,initial-scale=1'>\
<body%20style='margin:0;height:100vh;background:%23ff8;touch-action:none;user-select:none;-webkit-user-select:none'>\
<div%20id=m%20style='position:fixed;width:60px;height:60px;margin:-30px;left:-99px'></div>\
<script>n=0;onpointerdown=e=>{m.style.left=e.clientX+'px';m.style.top=e.clientY+'px';m.style.background=n++%252?'%230c0':'%23f0f'}</script>";

struct Session {
    screen: Option<Screen>,
    hid: Option<Hid>,
    axes: usize,
}

pub fn run(args: &[&str]) -> i32 {
    let (mut map, mut capture, mut bluetooth, mut client) = (PointerMap::Absolute, true, true, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--map" => match it.next().and_then(|m| PointerMap::parse(m)) {
                Some(m) => map = m,
                None => {
                    say!("--map needs abs, abs-rel or rel");
                    return 2;
                }
            },
            "--no-capture" => capture = false,
            "--no-bt" => bluetooth = false,
            "--client" => client = it.next().map(|s| s.to_string()),
            other => {
                say!("unknown option {other}");
                return 2;
            }
        }
    }
    if crate::phone_in_use() {
        say!("{}", crate::PHONE_IN_USE);
        return 2;
    }
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "bt=info".into()))
        .with_ansi(false)
        .try_init();
    // before anything touches the phone
    if let Err(e) = crate::halt::watch() {
        say!("{e}");
        return 2;
    }
    // drop order: input is released first, capture stops, then csmuxd goes
    // M0_MUX=1: the device server alone, for an install with nothing else on USB
    let serve = capture || std::env::var_os("M0_MUX").is_some();
    let mux = if serve { Muxd::start() } else { None };
    if serve && mux.is_none() {
        return 1;
    }
    let screen = capture.then(|| {
        // csmuxd first: capture reaches lockdown through it
        std::thread::sleep(Duration::from_millis(500));
        Screen::start(Options { valeria_flag: std::env::var_os("M0_DEMO").is_some(), ..Options::default() })
    });
    let hid = match bluetooth.then(|| Hid::start(map, client)).transpose() {
        Ok(h) => h,
        Err(e) => {
            say!("Bluetooth: {e}");
            None
        }
    };
    let mut s = Session { screen, hid, axes: 0 };
    say!("ready for commands");
    // read apart: a halt must not wait for the next command
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || std::io::stdin().lock().lines().map_while(Result::ok).all(|l| tx.send(l).is_ok()));
    while let Some(line) = crate::halt::next_line(&rx) {
        let line = line.trim();
        if line == "quit" {
            break;
        }
        if line.is_empty() {
            continue;
        }
        say!("> {line}");
        if let Err(e) = s.command(line) {
            say!("error: {e}");
            if let Some(h) = &s.hid {
                h.release_all();
            }
        }
    }
    drop(s.hid.take());
    drop(s.screen.take());
    drop(mux);
    0
}

fn num<T: std::str::FromStr>(v: Option<&&str>) -> Result<T, String> {
    v.and_then(|s| s.parse().ok()).ok_or_else(|| "a number is missing or wrong".into())
}

/// `\n`, `\t`, `\\` and `\u{HEX}`: so that a command file stays plain ASCII.
fn unescape(s: &str) -> Result<String, String> {
    let (mut out, mut rest) = (String::with_capacity(s.len()), s);
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let (c, used) = match tail.chars().next() {
            Some('n') => ('\n', 1),
            Some('t') => ('\t', 1),
            Some('\\') => ('\\', 1),
            Some('u') => {
                let hex = tail[1..].strip_prefix('{').and_then(|h| h.split_once('}')).ok_or("\\u{HEX}")?.0;
                (u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).ok_or("no such character")?, hex.len() + 3)
            }
            _ => return Err("only \\n, \\t, \\\\ and \\u{HEX}".into()),
        };
        out.push(c);
        rest = &tail[used..];
    }
    Ok(out + rest)
}

impl Session {
    fn screen(&self) -> Result<&Screen, String> {
        self.screen.as_ref().ok_or_else(|| "no capture in this session".into())
    }

    fn hid(&self) -> Result<&Hid, String> {
        self.hid.as_ref().ok_or_else(|| "no Bluetooth in this session".into())
    }

    fn command(&mut self, line: &str) -> Result<(), String> {
        let w: Vec<&str> = line.split_whitespace().collect();
        let rest = line.split_once(' ').map_or("", |(_, r)| r);
        match w[0] {
            "shot" => self.shot(w.get(1).unwrap_or(&"shot"))?,
            "page" => self.page()?,
            "probe" => self.probe()?,
            "grid" => self.grid(w.get(1).map_or(Ok(50), |_| num(w.get(1)))?)?,
            "ptr" => self.ptr()?,
            "tap" => self.hid()?.tap(num(w.get(1))?, num(w.get(2))?)?,
            "at" => self.hid()?.at(num(w.get(1))?, num(w.get(2))?)?,
            "down" => self.hid()?.buttons(1)?,
            "up" => self.hid()?.buttons(0)?,
            "rel" => self.hid()?.rel(num(w.get(1))?, num(w.get(2))?)?,
            "rmove" => self.hid()?.rmove(num(w.get(1))?, num(w.get(2))?)?,
            "follow" | "followup" => {
                // `followup STEP UP X,Y ...`: the release comes UP ms after the last move, otherwise STEP
                let more = (w[0] == "followup") as usize;
                let p = w.get(2 + more..).unwrap_or_default().iter().map(|q| q.split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))).collect::<Option<Vec<(f64, f64)>>>().ok_or("X,Y ...")?;
                if p.is_empty() {
                    return Err("X,Y ...".into());
                }
                self.hid()?.follow(num(w.get(1))?, num(w.get(1 + more))?, &p)?
            }
            "path" => {
                let v = w[1..].iter().map(|v| v.parse::<f64>().map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>()?;
                let [x1, y1, x2, y2, ms, rest, ease, jit, step] = v[..] else { return Err("path X1 Y1 X2 Y2 MS REST EASE JIT STEP".into()) };
                self.hid()?.path((x1, y1), (x2, y2), ms, rest, ease as u8, jit, step)?
            }
            "drag" => self.hid()?.drag((num(w.get(1))?, num(w.get(2))?), (num(w.get(3))?, num(w.get(4))?), num(w.get(5))?, w.get(6).map_or(Ok(0), |_| num(w.get(6)))?)?,
            "click" => self.hid()?.click_with(num(w.get(1))?, num(w.get(2))?, num(w.get(3))?)?,
            "globe" => self.hid()?.globe(input::keys::chord(rest).ok_or("unknown key")?)?,
            "consumer" => self.hid()?.consumer(u16::from_str_radix(w.get(1).unwrap_or(&""), 16).map_err(|e| e.to_string())?)?,
            "sched" => self.hid()?.sched(num(w.get(1))?, num(w.get(2))?, num(w.get(3))?, num(w.get(4))?)?,
            "burst" => self.hid()?.burst(num(w.get(1))?, num(w.get(2))?, num(w.get(3))?, num(w.get(4))?)?,
            "stream" => self.hid()?.stream(w.get(1) == Some(&"rel"), num(w.get(2))?, num(w.get(3))?, num(w.get(4))?, num(w.get(5))?)?,
            "wheels" => {
                let p = w[1..].iter().map(|q| { let mut v = q.split(','); Some((v.next()?.parse().ok()?, v.next()?.parse().ok()?, v.next()?.parse().ok()?)) }).collect::<Option<Vec<_>>>().ok_or("MS,WHEEL,PAN ...")?;
                self.hid()?.wheels(&p)?
            }
            "wheel" => self.hid()?.wheel(num(w.get(1))?)?,
            "settle" => self.hid()?.settle_ms.store(num(w.get(1))?, Ordering::Relaxed),
            "pressms" => self.hid()?.press_ms.store(num(w.get(1))?, Ordering::Relaxed),
            "rehid" => {
                let map = self.hid.as_ref().map_or(PointerMap::Absolute, |h| h.map);
                std::env::set_var("M0_ORDER", w.get(1).unwrap_or(&"rak"));
                std::env::set_var("M0_GAP", w.get(2).unwrap_or(&"0"));
                drop(self.hid.take());
                crate::halt::pause(Duration::from_millis(w.get(3).and_then(|v| v.parse().ok()).unwrap_or(300)));
                crate::halt::may_send()?;
                self.hid = Some(Hid::start(map, None)?);
            }
            "chordms" => self.hid()?.chord_ms.store(num(w.get(1))?, Ordering::Relaxed),
            "raw" => self.hid()?.raw(num(w.get(1))?, &w[2..])?,
            "key" => self.hid()?.stroke(input::keys::chord(rest).ok_or("unknown key")?)?,
            "type" => say!("typed at {:.0} characters/s", self.hid()?.text(rest)?),
            "uni" => {
                // the text as it stands, spaces included
                let text = line.splitn(3, ' ').nth(2).unwrap_or("");
                say!("uni: {}", self.hid()?.uni(num(w.get(1))?, &unescape(text)?)?)
            }
            "ancs" => crate::hid::ancs(self.hid()?.client().ok_or("no phone is subscribed yet")?),
            "busy" => self.busy(num(w.get(1))?)?,
            "soak" => self.soak(num(w.get(1))?, w.get(2).map_or(Ok(20), |_| num(w.get(2)))?)?,
            "stats" => say!("{}", self.screen()?.take_timing().text()),
            "wait" => crate::halt::pause(Duration::from_millis(num(w.get(1))?)),
            _ => println!("{HELP}"),
        }
        Ok(())
    }

    fn shot(&self, name: &str) -> Result<(), String> {
        let f = self.screen()?.latest().ok_or("no frame yet")?;
        let p = out_dir().join(format!("{}.jpg", name.replace(['/', '\\', ':', '.'], "_")));
        f.save(&p)?;
        let pl = f.planes();
        say!("{} ({}x{}, frame {}, {:.1} s old)", p.display(), pl.width, pl.height, f.seq, f.at.elapsed().as_secs_f64());
        Ok(())
    }

    fn page(&self) -> Result<(), String> {
        let h = self.hid()?;
        let key = |k: &str| h.stroke(input::keys::chord(k).expect("chord"));
        let pause = |ms| crate::halt::pause(Duration::from_millis(ms));
        key("cmd+space")?;
        pause(1000);
        h.text("safari")?;
        pause(1000);
        key("return")?;
        pause(2000);
        key("cmd+t")?;
        pause(1000);
        key("cmd+l")?;
        pause(700);
        say!("typed the page address at {:.0} characters/s", h.text(PAGE)?);
        key("return")?;
        pause(1500);
        match self.screen()?.latest().and_then(|f| vision::page(&f.planes())) {
            Some(r) => say!("test page is up: {r:?}"),
            None => say!("the test page is not on screen: `shot` shows what is"),
        }
        Ok(())
    }

    /// Taps at a commanded position and reads where the page says it landed.
    fn tap_and_read(&self, x: f64, y: f64) -> Result<Option<(f64, f64, f64)>, String> {
        let s = self.screen()?;
        let before = s.latest().ok_or("no frame yet")?;
        let old = vision::mark(&before.planes()).map(|m| m.0);
        let t = Instant::now();
        self.hid()?.tap(x, y)?;
        let (mut seq, end) = (before.seq, Instant::now() + Duration::from_millis(1200));
        while Instant::now() < end {
            let Some(f) = s.newer(seq, Duration::from_millis(100)) else { continue };
            seq = f.seq;
            if vision::mark(&f.planes()).is_some_and(|m| Some(m.0) != old) {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                // the square moves in one step, but read it once the picture is still
                let f = s.settled(Duration::from_millis(60), Duration::from_millis(300)).unwrap_or(f);
                return Ok(vision::mark(&f.planes()).map(|(_, x, y)| (x, y, ms)));
            }
        }
        Ok(None)
    }

    fn probe(&mut self) -> Result<(), String> {
        let mut seen = Vec::new();
        for (x, y) in [(0.42, 0.42), (0.6, 0.45), (0.47, 0.58), (0.58, 0.6)] {
            match self.tap_and_read(x, y)? {
                Some((a, b, _)) => {
                    say!("sent {x:.2},{y:.2} landed {a:.3},{b:.3}");
                    seen.push(((x, y), (a, b)));
                }
                None => say!("sent {x:.2},{y:.2}: no touch seen"),
            }
        }
        if seen.len() < 3 {
            return Err("fewer than 3 of 4 taps arrived: is the test page up and AssistiveTouch on?".into());
        }
        let miss = |m: usize| -> f64 {
            seen.iter()
                .map(|((x, y), (a, b))| {
                    let (p, q) = vision::apply(m, *x, *y);
                    (p - a).hypot(q - b)
                })
                .sum()
        };
        self.axes = (0..8).min_by(|a, b| miss(*a).total_cmp(&miss(*b))).unwrap_or(0);
        say!("axes: picture = ({}), mean miss {:.4} of the screen", vision::AXES[self.axes], miss(self.axes) / seen.len() as f64);
        Ok(())
    }

    fn grid(&mut self, n: usize) -> Result<(), String> {
        if n >= 50 {
            self.probe()?;
        }
        let f = self.screen()?.latest().ok_or("no frame yet")?;
        let (w, h) = (f.planes().width as f64, f.planes().height as f64);
        let r = vision::page(&f.planes()).ok_or("the test page is not on screen")?;
        // clear of Safari's bars, which float over the page
        let (x0, x1) = (r.x0 + 0.1, r.x1 - 0.1);
        let (y0, y1) = (r.y0 + 0.1, r.y1 - 0.16);
        let cols = if h > w { 5 } else { 10 };
        let rows = n.div_ceil(cols);
        let side = if h > w { "portrait" } else { "landscape" };
        let step = |i: usize, n: usize| if n > 1 { i as f64 / (n - 1) as f64 } else { 0.5 };
        let mut csv = String::from("target_x,target_y,landed_x,landed_y,error_pt,ms\n");
        let (mut errors, mut times, mut missed) = (Vec::new(), Vec::new(), 0);
        for i in 0..n {
            // a stride through the grid, so the pointer makes long moves too
            let k = (i * 17) % n;
            let (tx, ty) = (x0 + (x1 - x0) * step(k % cols, cols), y0 + (y1 - y0) * step(k / cols, rows));
            let (cx, cy) = vision::invert(self.axes, tx, ty);
            match self.tap_and_read(cx, cy)? {
                Some((a, b, ms)) => {
                    let e = ((a - tx) * w).hypot((b - ty) * h) / SCALE;
                    csv += &format!("{tx:.4},{ty:.4},{a:.4},{b:.4},{e:.2},{ms:.0}\n");
                    errors.push(e as f32);
                    times.push(ms as f32);
                }
                None => {
                    missed += 1;
                    csv += &format!("{tx:.4},{ty:.4},,,,\n");
                }
            }
        }
        let p = out_dir().join(format!("grid-{side}.csv"));
        std::fs::write(&p, csv).map_err(|e| e.to_string())?;
        let worst = pct(&errors, 1.0);
        let pass = missed == 0 && worst as f64 <= LIMIT_PT;
        say!(
            "0.1 {side} {}: {} of {n} taps seen, error pt p50 {:.1} p95 {:.1} max {worst:.1}, command to visible ms p50 {:.0} p95 {:.0} ({})",
            if pass { "PASS" } else { "FAIL" }, n - missed, pct(&errors, 0.5), pct(&errors, 0.95), pct(&times, 0.5), pct(&times, 0.95), p.display()
        );
        Ok(())
    }

    fn ptr(&self) -> Result<(), String> {
        let (s, h) = (self.screen()?, self.hid()?);
        let (a, b) = ((0.35, 0.4), (0.65, 0.6));
        let quiet = Duration::from_millis(400);
        h.at(a.0, a.1)?;
        crate::halt::pause(Duration::from_millis(500));
        let first = s.settled(quiet, Duration::from_secs(2)).ok_or("no frame yet")?;
        let t = Instant::now();
        h.at(b.0, b.1)?;
        let (mut frames, mut seq) = (Vec::new(), first.seq);
        while t.elapsed() < Duration::from_millis(1200) {
            if let Some(f) = s.newer(seq, Duration::from_millis(100)) {
                seq = f.seq;
                frames.push(f);
            }
        }
        let last = frames.last().ok_or("the picture did not change: no pointer visible (AssistiveTouch off, or the phone is locked)")?;
        first.save(&out_dir().join("ptr-before.jpg"))?;
        last.save(&out_dir().join("ptr-after.jpg"))?;
        let mut found = 0;
        for (what, p) in [("left", a), ("arrived at", b)] {
            let (x, y) = vision::apply(self.axes, p.0, p.1);
            let (n, bx) = vision::changed_near(&first.planes(), &last.planes(), x, y, 180).ok_or("the picture changed size")?;
            if n < 200 {
                say!("nothing changed where the pointer {what} {x:.2},{y:.2} ({n} pixels)");
                continue;
            }
            found += 1;
            let (w, ht) = (last.planes().width as f64, last.planes().height as f64);
            let (cx, cy) = ((bx[0] + bx[2]) as f64 / 2.0, (bx[1] + bx[3]) as f64 / 2.0);
            say!(
                "pointer {what} {x:.2},{y:.2}: {}x{} px, centre off by {:.1} pt",
                bx[2] - bx[0], bx[3] - bx[1], (cx - x * w).hypot(cy - y * ht) / SCALE
            );
        }
        let (x, y) = vision::apply(self.axes, b.0, b.1);
        let moving = frames.iter().rev().find(|f| vision::changed_near(&f.planes(), &last.planes(), x, y, 180).is_some_and(|(n, _)| n > 60));
        say!(
            "0.5 pointer {}: glide and settle {:.0} ms. Look at m0-out/ptr-after.jpg to confirm",
            if found == 2 { "PASS" } else { "FAIL" },
            moving.map_or(0.0, |f| (f.at - t).as_secs_f64() * 1000.0)
        );
        Ok(())
    }

    fn busy(&self, secs: u64) -> Result<(), String> {
        let (s, h) = (self.screen()?, self.hid()?);
        h.at(0.5, 0.5)?;
        s.take_timing();
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) && !crate::halt::halted() {
            let down = t.elapsed().as_secs() % 4 < 2;
            h.wheel(if down { -3 } else { 3 })?;
            crate::halt::pause(Duration::from_millis(15));
        }
        let tm = s.take_timing();
        say!("0.4 decode under load: {:.0} fps, {}", tm.decode_ms.len() as f64 / secs as f64, tm.text());
        Ok(())
    }

    fn soak(&self, minutes: u64, nudge_s: u64) -> Result<(), String> {
        let s = self.screen()?;
        let load = Load::start()?;
        let (start, mut nudged) = (Instant::now(), Instant::now());
        let (mut nudges, mut nudge_errors, mut black_s) = (0u32, 0u32, 0u32);
        let pings = |s: &Screen| s.usb.get().map_or(0, |u| u.pings.load(Ordering::Relaxed));
        let pings0 = pings(s);
        s.take_timing();
        for sec in 1..=minutes * 60 {
            crate::halt::pause((start + Duration::from_secs(sec)).saturating_duration_since(Instant::now()));
            if crate::halt::halted() {
                return Err(crate::halt::WHY.into());
            }
            if nudge_s > 0 && nudged.elapsed().as_secs() >= nudge_s {
                nudged = Instant::now();
                nudges += 1;
                let y = 0.5 + 0.004 * (nudges % 2) as f64;
                if let Err(e) = self.hid()?.at(0.015, y) {
                    nudge_errors += 1;
                    say!("nudge: {e}");
                }
            }
            let bright = s.latest().map_or(0.0, |f| vision::brightness(&f.planes()));
            black_s += (bright < 18.0) as u32;
            if sec % 60 == 0 {
                say!("minute {}: {}; {}; new sessions {}, luma {bright:.0}, black {black_s} s", sec / 60, s.take_timing().text(), load.text(), pings(s) - pings0);
            }
            if sec % 300 == 0 || sec == minutes * 60 {
                let _ = self.shot(&format!("soak-{:02}", sec / 60));
            }
        }
        say!(
            "0.4 soak done: {minutes} min, {}, capture restarts {}, black {black_s} s, nudges {nudges} (failed {nudge_errors}). Check the last soak shot is not the lock screen",
            load.text(), pings(s) - pings0
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_page_can_be_typed_and_has_no_raw_spaces() {
        assert!(super::PAGE.chars().all(|c| input::keys::us_char(c).is_some()));
        assert!(!super::PAGE.contains(' ') && !super::PAGE.contains('#'));
    }
}
