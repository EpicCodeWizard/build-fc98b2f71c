//! Recall and speed of text recognition on made-up screens.
//!
//! `cargo run --release -p vision --example ocr [-- --dump DIR | --misses | --sweep]`

mod screens;

use std::time::Instant;

use screens::{percentile, Screen};
use vision::{find, find_all, Found, Ocr, TextLine, TextQuery, Tune, WindowsOcr};

/// Whether tapping by this label would land on it.
fn hit(lines: &[TextLine], l: &screens::Label) -> bool {
    let q = TextQuery::from(l.text.as_str());
    let on = |m: &vision::Match| l.bounds.grow(6.0).contains(m.bounds.center());
    match find(lines, &q) {
        Found::One(m) => on(&m),
        // the same label twice on one screen: enough that this one is among them
        Found::Ambiguous(v) => v.iter().any(on),
        Found::None { .. } => find_all(lines, &q).iter().any(on),
    }
}

#[derive(Default)]
struct Tally {
    labels: usize,
    found: usize,
    exact: usize,
    ms: Vec<f64>,
}

fn run(o: &dyn Ocr, all: &[Screen], misses: bool) -> Tally {
    let mut t = Tally::default();
    for s in all {
        let mut lines = Vec::new();
        for _ in 0..3 {
            let at = Instant::now();
            lines = o.read(&s.planes(), None);
            t.ms.push(at.elapsed().as_secs_f64() * 1e3);
        }
        for l in &s.labels {
            t.labels += 1;
            t.exact += lines.iter().any(|r| r.text.contains(&l.text)) as usize;
            if hit(&lines, l) {
                t.found += 1;
            } else if misses {
                let near = lines.iter().filter(|r| r.bounds.intersect(&l.bounds).area() > 0.0).map(|r| r.text.as_str()).collect::<Vec<_>>();
                println!("  {}: {:?} read as {near:?}", s.name, l.text);
            }
        }
    }
    t
}

fn report(name: &str, mut t: Tally) {
    println!(
        "{name:<48} recall {:6.2}%  verbatim {:6.2}%  of {} labels  p50 {:6.1} ms  p95 {:6.1} ms",
        100.0 * t.found as f64 / t.labels as f64,
        100.0 * t.exact as f64 / t.labels as f64,
        t.labels,
        percentile(&mut t.ms, 0.5),
        percentile(&mut t.ms, 0.95)
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let all = screens::all();
    println!("{} screens, {} logical CPUs", all.len(), std::thread::available_parallelism().map_or(0, |n| n.get()));
    if let Some(i) = args.iter().position(|a| a == "--dump") {
        let dir = std::path::Path::new(&args[i + 1]);
        for s in &all {
            let mut pgm = format!("P5 {} {} 255\n", s.w, s.h).into_bytes();
            pgm.extend_from_slice(&s.y);
            std::fs::write(dir.join(format!("{}.pgm", s.name)), pgm).expect("write");
            let t: String = s.labels.iter().map(|l| format!("{}\t{}\t{}\t{}\t{}\n", l.bounds.x, l.bounds.y, l.bounds.w, l.bounds.h, l.text)).collect();
            std::fs::write(dir.join(format!("{}.tsv", s.name)), t).expect("write");
        }
        return;
    }
    if args.iter().any(|a| a == "--sweep") {
        let tunes = [1, 2, 4, 8, 12].into_iter().flat_map(|bands| [1.5, 2.0, 2.5, 0.0].map(|density| Tune { bands, density }));
        for tune in tunes {
            report(&format!("{tune:?}"), run(&WindowsOcr::tuned(&["en-US"], tune).expect("engine"), &all, false));
        }
        return;
    }
    let o = WindowsOcr::new(&["en-US"]).expect("engine");
    let misses = args.iter().any(|a| a == "--misses");
    for w in [750, 1179, 1284] {
        let some: Vec<Screen> = screens::all().into_iter().filter(|s| s.w.min(s.h) == w).collect();
        report(&format!("Windows.Media.Ocr, {w} across"), run(&o, &some, false));
    }
    let (mut n, mut ok) = (0, 0);
    for s in &all {
        for l in s.labels.iter().filter(|l| l.text.contains(|c: char| c.is_ascii_digit())) {
            let lines = o.read(&s.planes(), Some(l.bounds.grow(40.0)));
            n += 1;
            let same = lines.iter().any(|r| r.text.contains(&l.text));
            ok += same as usize;
            if misses && !same {
                println!("  {}: {:?} copied as {:?}", s.name, l.text, lines.iter().map(|r| r.text.as_str()).collect::<Vec<_>>());
            }
        }
    }
    println!("copying a number from its own region, verbatim: {ok} of {n}");
    report("Windows.Media.Ocr, all", run(&o, &all, misses));
}
