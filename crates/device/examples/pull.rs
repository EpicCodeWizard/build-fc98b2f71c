// pull DEST: serves "pull\n" lines on stdin: copies the probe's newest log to DEST and prints its size
use phone::Device;
use std::io::BufRead;
fn main() {
    let dest = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let m = device::Mux::default();
    let p = m.phone(&m.phones().unwrap()[0].udid);
    let app = p.apps(false).unwrap().into_iter().find(|a| a.bundle_id.contains("inputprobe")).expect("probe installed").bundle_id;
    println!("app {app}");
    let go = || {
        let mut v: Vec<_> = p.ls(Some(&app), "/").unwrap().into_iter().filter(|e| e.name.starts_with("events-")).collect();
        v.sort_by_key(|e| e.name.trim_start_matches("events-").trim_end_matches(".jsonl").parse::<u64>().unwrap_or(0));
        if std::env::args().nth(2).as_deref() == Some("all") {
            for e in &v {
                let to = dest.with_file_name(&e.name);
                let _ = std::fs::remove_file(&to);
                println!("{} {} {:?}", e.name, e.size, p.pull(Some(&app), &e.name, &to).map_err(|e| e.detail));
            }
            return;
        }
        let Some(e) = v.last() else { return println!("no log") };
        let _ = std::fs::remove_file(&dest);
        println!("{} {:?}", e.name, p.pull(Some(&app), &e.name, &dest).map_err(|e| e.detail));
    };
    if std::env::args().nth(2).is_some() { return go(); }
    for l in std::io::stdin().lock().lines() { if l.is_err() { break } go(); }
}
