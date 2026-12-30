//! `iphone-mcp bench`: the performance table with real numbers, for everything that needs no
//! phone, and a comparison that fails when a row got slower.
//!
//! Pictures are made up. Recordings of a real phone are used only when their path is given; just
//! times and counts are read from them.

mod load;
mod report;
mod screen;
mod shim;

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eyes::{Camera, Config, Heat, Pace, Source};
use phone::{Eyes, Picture, VideoState};
use pipe::{Answer, Client, Connection, Hello, Server, Service, Status};
use proto::wire::{Call, Image};
use vision::{DEFAULT_LONG_EDGE, DEFAULT_QUALITY, Encoder, Ocr, Reader, Rect, Template, Thumb, WindowsOcr};

pub use load::Load;
use load::Clock;
pub use report::{Report, Row, Timed, compare, merge};
use screen::Screen;

const HELP: &str = "\
bench [options]                    measure, and print the table
  --json FILE                      also write it as JSON
  --recording FILE                 a .vrec, .csrec or raw H.264 file for the decode rows; repeatable
  --exe FILE                       the iphone-mcp.exe for the start-up rows
  --size WxH                       the made-up pictures' size (1284x2778)
  --quick                          a tenth of the samples: shows that it runs, says nothing about speed
  --compare OLD.json[,OLD.json..]  measure, then exit with 1 if a p95 got over 10% worse,
                                   or with 2 if the CPU was too busy to tell
  --with NEW.json[,NEW.json..]     compare with these runs instead of measuring
Several files count as repeated runs of one build: the median of each row is used.";

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub recordings: Vec<PathBuf>,
    pub exe: Option<PathBuf>,
    pub size: (usize, usize),
    pub quick: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options { recordings: Vec::new(), exe: None, size: (1284, 2778), quick: false }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Args {
    run: Options,
    json: Option<PathBuf>,
    base: Vec<PathBuf>,
    with: Vec<PathBuf>,
}

fn parse(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args::default();
    let mut it = args.iter();
    let files = |s: &String| s.split(',').filter(|f| !f.is_empty()).map(PathBuf::from).collect::<Vec<_>>();
    while let Some(k) = it.next() {
        let mut value = || it.next().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--json" => a.json = Some(value()?.into()),
            "--recording" => a.run.recordings.push(value()?.into()),
            "--exe" => a.run.exe = Some(value()?.into()),
            "--size" => {
                let v = value()?;
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                a.run.size = size.filter(|(w, h)| (320..=8192).contains(w) && (320..=8192).contains(h)).ok_or(format!("{v} is no size like 1284x2778"))?;
            }
            "--quick" => a.run.quick = true,
            "--compare" => a.base = files(value()?),
            "--with" => a.with = files(value()?),
            "help" | "--help" | "-h" => return Ok(None),
            _ => return Err(format!("unknown option {k}\n{HELP}")),
        }
    }
    if a.base.is_empty() && !a.with.is_empty() {
        return Err("--with needs --compare".into());
    }
    Ok(Some(a))
}

/// Runs the command line after `bench`. 0: done; 1: something got slower; 2: could not tell.
pub fn main(args: &[String]) -> i32 {
    match command(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

fn command(args: &[String]) -> Result<i32, String> {
    let Some(a) = parse(args)? else {
        println!("{HELP}");
        return Ok(0);
    };
    // before minutes of measuring
    let base = if a.base.is_empty() { None } else { Some(read(&a.base)?) };
    let new = if a.with.is_empty() { run(&a.run, &|what| eprintln!("measuring: {what}")) } else { read(&a.with)? };
    if let Some(p) = &a.json {
        let j = serde_json::to_string_pretty(&new).map_err(|e| e.to_string())?;
        std::fs::write(p, j).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    if a.with.is_empty() {
        print!("{}", new.text());
    }
    let Some(base) = base else { return Ok(0) };
    let (table, slower) = compare(&base, &new)?;
    print!("\n{table}");
    if slower.is_empty() {
        return Ok(0);
    }
    eprintln!("over 10% slower at p95: {}", slower.join(", "));
    // the same build differs from itself by 30% on a PC that is compiling something
    if base.busy() || new.busy() {
        return Err("other programs kept the CPU busy, so this proves nothing: measure again on an idle PC".into());
    }
    Ok(1)
}

fn read(files: &[PathBuf]) -> Result<Report, String> {
    let one = |p: &PathBuf| {
        let e = |e: &dyn std::fmt::Display| format!("{}: {e}", p.display());
        serde_json::from_str::<Report>(&std::fs::read_to_string(p).map_err(|x| e(&x))?).map_err(|x| e(&x))
    };
    merge(files.iter().map(one).collect::<Result<_, _>>()?).ok_or("no runs to compare with".into())
}

struct Bench<'a> {
    rows: Vec<Row>,
    /// Divides every sample count.
    less: usize,
    say: &'a dyn Fn(&str),
}

type Target = Option<(f64, f64)>;

impl Bench<'_> {
    /// Times `f` `n` times, after one turn that only warms up.
    fn time<R>(&mut self, id: &str, what: &str, target: Target, n: usize, mut f: impl FnMut(usize) -> R) {
        self.collect(id, what, target, n, |i| {
            let t = Instant::now();
            let r = f(i);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            black_box(r);
            Ok(ms)
        });
    }

    /// As `time`, where `f` measures by itself. Its first error ends the row.
    fn collect(&mut self, id: &str, what: &str, target: Target, n: usize, mut f: impl FnMut(usize) -> Result<f64, String>) {
        (self.say)(what);
        let mut clock = Clock::now();
        let r: Result<Vec<f64>, String> = f(0).and_then(|_| {
            clock = Clock::now();
            (0..(n / self.less).max(3)).map(&mut f).collect()
        });
        self.rows.push(match r {
            Ok(v) => Row::timed(id, what, target, v, clock.since()),
            Err(e) => Row::skipped(id, what, target, e),
        });
    }

    fn skip(&mut self, id: &str, what: &str, target: Target, why: &str) {
        self.rows.push(Row::skipped(id, what, target, why));
    }
}

/// Measures everything that needs no phone. `say` hears what comes next.
pub fn run(o: &Options, say: &dyn Fn(&str)) -> Report {
    let before = Clock::now();
    std::thread::sleep(Duration::from_millis(500));
    let before = before.since().unwrap_or_default();
    let all = Clock::now();
    let mut b = Bench { rows: Vec::new(), less: if o.quick { 10 } else { 1 }, say };
    decode(&mut b, &o.recordings);
    pictures(&mut b, o.size);
    pipes(&mut b);
    starts(&mut b, o.exe.clone().or_else(shim::find).as_deref());
    needs_a_phone(&mut b);
    Report {
        version: env!("CARGO_PKG_VERSION").into(),
        cpu: load::cpu_name(),
        threads: std::thread::available_parallelism().map_or(0, |n| n.get()),
        picture: (o.size.0 as u32, o.size.1 as u32),
        before,
        during: all.since().unwrap_or_default(),
        rows: b.rows,
    }
}

/// The product's own path from the last USB byte to a readable picture, at the recorded pace.
fn decode(b: &mut Bench, files: &[PathBuf]) {
    const WHOLE: (&str, &str, Target) = ("publish", "Picture received to published", Some((8.0, 14.0)));
    if files.is_empty() {
        return b.skip(WHOLE.0, WHOLE.1, WHOLE.2, "no --recording given");
    }
    let several = files.len() > 1;
    for (i, file) in files.iter().enumerate() {
        // by number: a file name may say whose phone it was
        let tag = |s: &str, gap: &str| if several { format!("{s}{gap}{}", i + 1) } else { s.to_string() };
        let (id, what) = (tag(WHOLE.0, "-"), tag(WHOLE.1, ", recording "));
        (b.say)(&what);
        let clock = Clock::now();
        match play(file) {
            Err(e) => b.skip(&id, &what, WHOLE.2, &e),
            Ok(s) => {
                let cpu = clock.since();
                let f = |v: &[f32]| v.iter().map(|&x| x as f64).collect::<Vec<_>>();
                let mut row = Row::timed(&id, &what, WHOLE.2, f(&s.publish_ms), cpu);
                row.note.get_or_insert(format!("{} decoded, {} passed over, {} corrupt, {} errors", s.decoded, s.skipped, s.corrupt, s.errors));
                b.rows.push(row);
                b.rows.push(Row::timed(&tag("decode", "-"), &tag("Decode alone", ", recording "), None, f(&s.decode_ms), cpu));
            }
        }
    }
}

fn play(file: &Path) -> Result<eyes::Stats, String> {
    if !file.exists() {
        return Err("there is no such recording".into());
    }
    let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let session = ext == "vrec" || ext == "csrec";
    let length = if session { capture::valeria::vrec::VrecReader::open(file)?.duration_s() } else { 0.0 };
    let c = Camera::new(Config { source: Source::Replay { file: file.to_owned(), pace: Pace::Recorded, repeat: false }, ..Config::default() });
    c.set_heat(Heat::Hot);
    c.wake().map_err(|e| e.detail)?;
    let start = Instant::now();
    c.newer(0, Duration::from_secs(20)).ok_or_else(|| c.trouble().unwrap_or("no picture in it".into()))?;
    let (mut last, mut had) = (0, Instant::now());
    // a still part of a session sends nothing for a while: only its length says it is over
    while start.elapsed().as_secs_f64() < length || had.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(50));
        if c.state() == VideoState::Lost {
            return Err(c.trouble().unwrap_or("the recording ended early".into()));
        }
        // not `latest`: that may wait for the decoder
        let id = c.thumbs(start).last().map_or(0, |t| t.id);
        if id != last {
            (last, had) = (id, Instant::now());
        }
    }
    let s = c.take_stats();
    c.stop();
    Ok(s)
}

fn pictures(b: &mut Bench, (w, h): (usize, usize)) {
    let font = screen::font();
    let s: Vec<Screen> = (0..4).map(|i| Screen::new(i as u64 + 1, w, h, i, font.as_ref())).collect();
    let k = vision::point_scale(w as u32, h as u32);

    let mut thumb = Vec::new();
    b.time("thumb", "Thumbnail, 1/8 size", None, 400, |i| vision::make_thumb(&s[i % 4].planes(), &mut thumb));
    let diff = Some((0.3, 0.3));
    let (t0, t1) = (Thumb::of(&s[0]), Thumb::of(&s[1]));
    b.time("diff-same", "Diff, nothing changed", diff, 1000, |_| vision::changed(t0, t0));
    b.time("diff-boxes", "Diff, regions of a new screen", diff, 1000, |_| vision::changed_boxes(t0, t1));

    // the default image is resize and encode in one; a picture already that size skips the resize
    let mut e = Encoder::new();
    let (sw, sh) = vision::fit(w as u32, h as u32, DEFAULT_LONG_EDGE);
    let small = Screen::new(9, sw as usize, sh as usize, 0, font.as_ref());
    let mut image = |p: &Screen| {
        let t = Instant::now();
        let r = e.image(&p.planes(), DEFAULT_LONG_EDGE, DEFAULT_QUALITY);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        r.map(|_| ms)
    };
    b.collect("image", "Screenshot: resize to 1280 and encode", Some((8.0, 15.0)), 300, |i| image(&s[i % 4]));
    b.collect("encode", "Encode alone, 1280", None, 300, |_| image(&small));
    b.collect("resize", "Resize alone (image less encode)", None, 300, |i| Ok((image(&s[i % 4])? - image(&small)?).max(0.0)));
    b.time("encode-native", "Encode, native size", None, 100, |i| capture::jpeg::encode_i420(&s[i % 4].planes(), DEFAULT_QUALITY));

    let icon = s[0].icons[2];
    match Template::cut(&s[0].planes(), icon) {
        Some(t) => {
            b.time("template", "Find an icon that is there", None, 60, |_| t.find(&s[0].planes(), None, Template::THRESHOLD));
            // blank below the top of the icons, so every size is tried
            let blank = Screen::new(10, w, (150.0 * k) as usize, 0, font.as_ref());
            let mut empty = s[1].clone();
            empty.y.fill(242);
            empty.y[..blank.y.len()].copy_from_slice(&blank.y);
            b.time("template-none", "Find an icon that isn't", None, 20, |_| t.find(&empty.planes(), None, Template::THRESHOLD));
        }
        None => b.skip("template", "Find an icon that is there", None, "no icon to look for at this size"),
    }
    let moved = s[0].with_pointer(11);
    b.time("pointer", "Find the pointer", None, 60, |_| vision::find_pointer(&s[0].planes(), &moved.planes(), None));

    text(b, &s, font.is_some(), k);
}

fn text(b: &mut Bench, s: &[Screen], font: bool, k: f32) {
    let rows: [(&str, &str, Target); 4] = [
        ("ocr", "OCR, full screen", Some((120.0, 250.0))),
        ("ocr-region", "OCR, a changed region", Some((25.0, 60.0))),
        ("ocr-next", "OCR, next picture, one label changed", Some((25.0, 60.0))),
        ("ocr-ready", "OCR result already prepared", Some((1.0, 1.0))),
    ];
    let engine = if font { WindowsOcr::new(&["en-US"]) } else { Err("no font to draw text with".into()) };
    let engine = match engine {
        Ok(e) => Arc::new(e),
        Err(e) => return rows.iter().for_each(|r| b.skip(r.0, r.1, r.2, &e)),
    };
    let lines = engine.read(&s[0].planes(), None);
    let (last, _) = s[0].rows.last().cloned().unwrap_or_default();
    let query = vision::TextQuery::from(last.as_str());
    if lines.is_empty() || !matches!(vision::find(&lines, &query), vision::Found::One(_)) {
        return rows.iter().for_each(|r| b.skip(r.0, r.1, r.2, "text recognition did not read the made-up screen, so its speed says nothing"));
    }
    let [full, region, next, ready] = rows;
    b.time(full.0, full.1, full.2, 100, |i| engine.read(&s[i % 4].planes(), None));
    let area = Rect::new(0.0, 300.0 * k, s[0].w as f32, 88.0 * k);
    b.time(region.0, region.1, region.2, 100, |i| engine.read(&s[i % 4].planes(), Some(area)));

    let reader = Reader::with_engine(engine.clone());
    let base = s[0].clone().frame();
    let _ = reader.read(&base);
    let mut id = 100;
    b.collect(next.0, next.1, next.2, 40, |i| {
        // a new picture each time, or it would come from memory
        id += 1;
        let f = s[0].wiped(id, i).frame();
        let t = Instant::now();
        reader.read(&f)?;
        Ok(t.elapsed().as_secs_f64() * 1e3)
    });
    let f = s[1].clone().wiped(1000, 0).frame();
    let _ = reader.read(&f);
    b.time(ready.0, ready.1, ready.2, 1000, |_| reader.read(&f));

    b.time("find", "Find a label", None, 1000, |_| vision::find(&lines, &query));
    b.time("find-none", "Find a label that isn't there", None, 1000, |_| vision::find(&lines, &"Software Update".into()));
}

struct Fake(Arc<[u8]>);

impl Service for Fake {
    fn call(&self, _: &Client, call: Call, _: &dyn Fn(f64, f64, String), _: &dyn Fn() -> bool) -> proto::Result<Answer> {
        let images = match call {
            Call::Screen(_) => vec![Image { mime: "image/jpeg".into(), width: 1, height: 1, data: self.0.clone() }],
            _ => Vec::new(),
        };
        Ok(Answer { body: serde_json::Value::Null, images })
    }
    fn client_gone(&self, _: &Client) {}
    fn retire(&self) {}
    fn paused(&self, _: bool) {}
    fn status(&self) -> Status {
        Status::default()
    }
}

/// Both ends in this process, over the real pipe and shared memory.
fn pipes(b: &mut Bench) {
    let name = format!(r"\\.\pipe\iphone-mcp.bench.{}", pipe::win::random_token());
    let both = Server::open(&name, 1, || ()).and_then(|s| {
        s.set_service(Arc::new(Fake(vec![7u8; 200 << 10].into())));
        let c = Connection::open(&name, &Hello { client: "bench".into(), build: 1 }).map_err(|_| "the pipe did not open".to_string())?;
        Ok((s, c))
    });
    let calls = [("pipe", "Pipe round trip", Call::Diagnose { phone: None }), ("pipe-image", "Pipe round trip with a 200 KB image", Call::Screen(Default::default()))];
    for (id, what, call) in calls {
        match &both {
            Err(e) => b.skip(id, what, None, e),
            // spaced as an agent's calls are: the other end has gone to sleep by then
            Ok((_, c)) => b.collect(id, what, None, 400, |_| {
                std::thread::sleep(Duration::from_millis(3));
                let t = Instant::now();
                c.call(call.clone()).map_err(|e| e.detail)?;
                Ok(t.elapsed().as_secs_f64() * 1e3)
            }),
        }
    }
}

fn starts(b: &mut Bench, exe: Option<&Path>) {
    let list = ("shim", "Shim process start to tools listed", Some((30.0, 80.0)));
    let first = ("first-call", "First call, no background process yet", Some((1000.0, 1000.0)));
    let Some(exe) = exe else {
        return [list, first].iter().for_each(|r| b.skip(r.0, r.1, r.2, "no iphone-mcp.exe beside this one: use --exe"));
    };
    b.collect(list.0, list.1, list.2, 40, |_| shim::start_to_tools(exe));
    b.collect(first.0, first.1, first.2, 10, |_| shim::first_call(exe));
    // the work of the shims we start would count as another program's
    b.rows.iter_mut().rev().take(2).filter_map(|r| r.timed.as_mut()).for_each(|t| t.cpu = None);
}

/// The rest of the table, so that nothing looks forgotten.
fn needs_a_phone(b: &mut Bench) {
    const WHY: &str = "needs a phone";
    for (id, what, target) in [
        ("action", "Overhead per batch action", Some((30.0, 60.0))),
        ("settled", "Screen settled to result sent, with image", Some((15.0, 30.0))),
        ("first-report", "Request to first input report queued", Some((2.0, 5.0))),
        ("tap", "Tap by coordinate, with the glide", Some((200.0, 350.0))),
        ("typing", "Typing, per character", Some((25.0, 25.0))),
        ("usb-switch", "USB mode switch", None),
    ] {
        b.skip(id, what, target, WHY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Result<Option<Args>, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn options() {
        assert_eq!(args(""), Ok(Some(Args::default())));
        let a = args("--quick --size 750x1334 --recording a.vrec --recording b.h264 --compare x.json,y.json --json r.json").unwrap().unwrap();
        assert_eq!((a.run.size, a.run.quick, a.run.recordings.len(), a.base.len()), ((750, 1334), true, 2, 2));
        assert_eq!(args("--help"), Ok(None));
        for bad in ["--size 5x5", "--size 9", "--json", "--with a.json", "what"] {
            assert!(args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_quick_run_fills_the_table() {
        let r = run(&Options { quick: true, exe: Some("no such.exe".into()), size: (750, 1334), ..Options::default() }, &|_| ());
        let row = |id: &str| r.rows.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id}"));
        for id in ["thumb", "diff-same", "image", "encode", "resize", "template", "pointer", "pipe", "pipe-image"] {
            assert!(row(id).timed.is_some(), "{id}: {:?}", row(id).note);
        }
        for id in ["publish", "shim", "first-call", "tap"] {
            assert!(row(id).timed.is_none() && row(id).note.is_some(), "{id}");
        }
        let mut ids: Vec<_> = r.rows.iter().map(|r| &r.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), r.rows.len());
        assert!(compare(&r, &r).unwrap().1.is_empty());
    }

    #[test]
    fn a_missing_recording_is_said() {
        assert!(play(Path::new("no-such-file.vrec")).unwrap_err().contains("no such"));
    }
}
