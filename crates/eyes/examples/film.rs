//! The pictures of a finished recording, for scripts:
//! `film <recording.mp4> <new folder>` writes each as a grey PGM and prints one line for it: name, from, to in seconds.
//! It fails on a picture that can't be decoded, so that none is passed over in silence.

#[path = "../tests/common/mod.rs"]
#[allow(dead_code)]
mod common;

use std::io::Write;
use std::path::PathBuf;

fn main() {
    let a: Vec<PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let [file, to] = &a[..] else {
        eprintln!("film <recording.mp4> <new folder>");
        std::process::exit(2);
    };
    std::fs::create_dir(to).expect("a folder that does not exist yet");
    let v = common::video(file);
    for (i, p) in v.iter().enumerate() {
        let name = format!("{i:05}.pgm");
        let mut f = std::fs::File::create_new(to.join(&name)).expect("create");
        write!(f, "P5\n{} {}\n255\n", p.width, p.luma.len() / p.width).and_then(|()| f.write_all(&p.luma)).expect("write");
        println!("{name} {:.4} {:.4}", p.from, p.to);
    }
    eprintln!("{} pictures", v.len());
}
