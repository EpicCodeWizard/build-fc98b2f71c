//! p50 and p95 of every stage on made-up screens at 1284 x 2778.
//!
//! `cargo run --release -p vision --example bench`

mod screens;

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use phone::Frame;
use screens::{one, percentile, Screen};
use vision::*;

fn time<R>(name: &str, target: &str, n: usize, mut f: impl FnMut(usize) -> R) {
    black_box(f(0));
    let mut v: Vec<f64> = (0..n)
        .map(|i| {
            let t = Instant::now();
            black_box(f(i));
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    println!("{name:<40} {:8.3} {:8.3}   {target}", percentile(&mut v, 0.5), percentile(&mut v, 0.95));
}

/// The same screen with its label `i` painted over by a block.
fn edited(name: &str, i: usize, id: u64) -> Screen {
    let mut s = one(name, false);
    let b = s.labels[i % s.labels.len()].bounds;
    let under = s.y[(b.y as usize - 3) * s.w + b.x as usize];
    for y in b.y as usize..b.bottom() as usize {
        s.y[y * s.w..][b.x as usize..b.right() as usize].fill(under);
    }
    let mut t = Vec::new();
    make_thumb(&s.planes(), &mut t);
    (s.thumb, s.id) = (t, id);
    s
}

fn main() {
    let o = Arc::new(WindowsOcr::new(&["en-US"]).expect("engine"));
    if std::env::args().any(|a| a == "--stress") {
        // two callers at once must each get their own text
        let (a, b) = (one("article", false), one("settings", true));
        let (wa, wb) = (o.read(&a.planes(), None), o.read(&b.planes(), None));
        std::thread::scope(|s| {
            for (p, want) in [(&a, &wa), (&b, &wb), (&a, &wa)] {
                let o = &o;
                s.spawn(move || (0..40).for_each(|_| assert_eq!(&o.read(&p.planes(), None), want)));
            }
        });
        // a cancelled read must leave the engine fit for the next one
        for i in 0..40 {
            let t = Instant::now();
            let _ = o.read_unless(&a.planes(), None, &|| t.elapsed().as_millis() > i % 12);
            let stop = t.elapsed();
            assert_eq!(o.read(&b.planes(), None), wb, "after a cancel");
            if i == 5 {
                println!("asked to stop after 5 ms, stopped after {:.1} ms", stop.as_secs_f64() * 1e3);
            }
        }
        println!("120 reads on 3 threads: every one the same");
        return;
    }
    // look at what `elements` finds
    if let Some(dir) = std::env::args().skip_while(|a| a != "--overlay").nth(1) {
        for (n, dark) in [("settings", true), ("home", false), ("code", false), ("wifi", false)] {
            let s = one(n, dark);
            let e = elements(&s.planes(), &o.read(&s.planes(), None));
            let j = Encoder::new().overlay(&s.planes(), &e, DEFAULT_LONG_EDGE, DEFAULT_QUALITY).expect("encode");
            std::fs::write(std::path::Path::new(&dir).join(format!("{n}.jpg")), j.data).expect("write");
        }
        return;
    }
    println!("{:<40} {:>8} {:>8}   target p50 / p95", "ms", "p50", "p95");
    let names = ["settings", "mail", "article", "home"];
    let s: Vec<Screen> = names.iter().map(|n| one(n, false)).collect();
    let mut thumb = Vec::new();
    time("thumb, 1/8", "", 300, |i| make_thumb(&s[i % 4].planes(), &mut thumb));
    let (a, b) = (Thumb::of(&s[0]), Thumb::of(&s[1]));
    time("changed, same screen", "0.3", 300, |_| changed(a, a));
    time("changed boxes, another screen", "0.3", 300, |_| changed_boxes(a, b));
    time("still, another screen", "0.3", 300, |_| still(a, b));

    let mut e = Encoder::new();
    for (i, n) in names.iter().enumerate() {
        time(&format!("image, long edge 1280, {n}"), "8 / 15", 200, |_| e.image(&s[i].planes(), DEFAULT_LONG_EDGE, DEFAULT_QUALITY).unwrap());
    }
    time("zoom, a quarter of the screen", "", 100, |_| e.zoom(&s[0].planes(), Rect::new(100.0, 700.0, 640.0, 1390.0), 1280, 80).unwrap());
    time("zoom, small (PNG tried)", "", 100, |_| e.zoom(&s[0].planes(), Rect::new(100.0, 700.0, 60.0, 60.0), 1280, 80).unwrap());

    time("OCR, whole screen", "120 / 250", 100, |i| o.read(&s[i % 4].planes(), None));
    let row = Rect::new(0.0, 900.0, 1284.0, 260.0);
    time("OCR, a changed region", "25 / 60", 100, |i| o.read(&s[i % 4].planes(), Some(row)));
    let base: Frame = Arc::new(one("settings", false));
    let r = Reader::with_engine(o.clone());
    r.read(&base).unwrap();
    let edits: Vec<Frame> = (0..12).map(|i| Arc::new(edited("settings", i, 100 + i as u64)) as Frame).collect();
    // the first turn only warms up, so use every picture once
    let mut next = edits.iter();
    time("OCR, next picture, one label changed", "25 / 60", 11, |_| {
        if let Some(f) = next.next() {
            r.read(f).unwrap();
        }
    });
    time("OCR, prepared", "1", 100, |_| r.read(&edits[10]).unwrap());

    let lines = o.read(&s[0].planes(), None);
    time("find text", "", 300, |_| find(&lines, &"Sounds & Haptics".into()));
    time("find text, not there", "", 300, |_| find(&lines, &"Software Update".into()));
    time("elements", "", 50, |i| elements(&s[i % 4].planes(), &lines));
    time("switches", "", 30, |i| switches(&s[i % 4].planes(), &lines, None));
    time("field for a label", "", 30, |_| field_for(&s[0].planes(), &lines, "Wi-Fi"));
    time("keyboard", "", 30, |i| keyboard(&s[i % 4].planes()));
    time("question in front, one picture", "", 30, |_| popup(&s[0].planes(), &lines, None));
    time("question in front, two pictures", "", 30, |_| popup(&s[0].planes(), &lines, Some(&s[1].planes())));
    time("back arrow", "", 30, |_| back_arrow(&s[0].planes(), &lines, None));
    time("picker, not there", "", 30, |_| picker(&s[0].planes(), &lines, (640.0, 1300.0)));
    time("slider, not there", "", 30, |_| slider(&s[0].planes(), (640.0, 1300.0)));
    let icon = s[3].labels.iter().find(|l| l.text == "Maps").unwrap().bounds;
    let (cx, _) = icon.center();
    let area = Rect::new(cx - 90.0, icon.y - 200.0, 180.0, 180.0);
    let t = Template::cut(&s[3].planes(), area).unwrap();
    time("template, there", "", 30, |_| t.find(&s[3].planes(), None, Template::THRESHOLD));
    time("template, not there (all sizes)", "", 10, |_| t.find(&s[1].planes(), None, Template::THRESHOLD));
    let mut moved = one("settings", false);
    for y in 0..57 {
        for x in 0..57 {
            if (x as f32 - 28.0).hypot(y as f32 - 28.0) < 28.0 {
                let p = &mut moved.y[(1500 + y) * 1284 + 600 + x];
                *p = (*p as f32 * 0.45 + 128.0 * 0.55) as u8;
            }
        }
    }
    time("find pointer", "", 50, |_| find_pointer(&s[0].planes(), &moved.planes(), None).unwrap());
}
