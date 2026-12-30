//! Numbers about AssistiveTouch's button, and its menu, in pictures of a phone at full size. Prints no text of the
//! screen and keeps no picture.
//!
//! `floating PICTURE...`: the button in each. `floating --menu BEFORE AFTER`: the open menu.
//! With `--at X Y`, in pixels, a button that isn't found is measured at that place.

mod picture;

use picture::Picture;
use vision::{Rect, assistive_menu, floating, point_scale};

/// The mean brightness of a square ring, `r` pixels from the middle.
fn ring(pic: &Picture, c: (f32, f32), r: f32) -> Option<f32> {
    let v: Vec<f32> = (-6..=6)
        .flat_map(|i| {
            let a = i as f32 / 12.0 * r;
            [(c.0 + r, c.1 + a), (c.0 - r, c.1 + a), (c.0 + a, c.1 + r), (c.0 + a, c.1 - r)]
        })
        .filter(|p| p.0 >= 0.0 && p.1 >= 0.0 && (p.0 as usize) < pic.w && (p.1 as usize) < pic.h)
        .map(|p| pic.y[p.1 as usize * pic.w + p.0 as usize] as f32)
        .collect();
    (v.len() > 12).then(|| v.iter().sum::<f32>() / v.len() as f32)
}

fn points(r: &Rect, k: f32, w: f32) -> String {
    format!("{:.1} x {:.1} pt, {:.1} from the left, {:.1} from the right, {:.1} from the top", r.w / k, r.h / k, r.x / k, (w - r.right()) / k, r.y / k)
}

fn main() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut at = None;
    if let Some(i) = args.iter().position(|a| a == "--at") {
        let v: Vec<f32> = args.drain(i..(i + 3).min(args.len())).skip(1).filter_map(|a| a.parse().ok()).collect();
        let [x, y] = v[..] else { return Err("--at X Y".into()) };
        at = Some((x, y));
    }
    if args.first().is_some_and(|a| a == "--menu") {
        let [_, a, b] = &args[..] else { return Err("--menu BEFORE AFTER".into()) };
        let (a, b) = (Picture::open(a)?, Picture::open(b)?);
        let lines = vision::WindowsOcr::new(&["en-US"]).map(|o| vision::Ocr::read(&o, &b.planes(), None))?;
        let k = point_scale(b.w as u32, b.h as u32);
        match assistive_menu(&a.planes(), &b.planes(), &lines) {
            Some(m) => println!("menu: {}, {} texts", points(&m.bounds, k, b.w as f32), m.items.len()),
            None => println!("no menu recognised"),
        }
        let v = vision::changed_boxes(thumb(&a).as_thumb(), thumb(&b).as_thumb());
        v.iter().for_each(|r| println!("  changed: {}", points(r, k, b.w as f32)));
        return Ok(());
    }
    for path in &args {
        let p = Picture::open(path)?;
        let k = point_scale(p.w as u32, p.h as u32);
        let f = floating(&p.planes());
        println!("{path}: {} x {}, {k} px a point", p.w, p.h);
        match &f {
            Some(f) => println!("  button, sure {}: {}", f.sure, points(&f.bounds, k, p.w as f32)),
            None => println!("  no button recognised"),
        }
        if let Some(c) = at.or(f.map(|f| f.bounds.center())) {
            let v: Vec<String> = (0..=44).step_by(2).filter_map(|r| Some(format!("{r}:{:.0}", ring(&p, c, r as f32 * k)?))).collect();
            println!("  brightness by points from the middle: {}", v.join(" "));
        }
    }
    Ok(())
}

struct Small(Vec<u8>, usize, usize);
impl Small {
    fn as_thumb(&self) -> vision::Thumb<'_> {
        (&self.0[..], self.1, self.2).into()
    }
}
fn thumb(p: &Picture) -> Small {
    let mut v = Vec::new();
    let (w, h) = vision::make_thumb(&p.planes(), &mut v);
    Small(v, w, h)
}
