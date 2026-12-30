//! What no reader may fall over.

use crate::find::tests::line;
use crate::synth::{Pic, Rng};
use crate::*;

/// Whatever the picture and the texts are, no reader falls over.
#[test]
fn no_reader_panics() {
    let mut r = Rng(11);
    for (w, h) in [(1, 1), (2, 1), (3, 2), (5, 90), (90, 5), (64, 64), (301, 300), (751, 401)] {
        for kind in 0..4 {
            let mut p = Pic::new(w, h, 200);
            for i in 0..p.y.len() {
                p.y[i] = match kind {
                    0 => r.next() as u8,
                    1 => ((i % w) / 9 % 2 * 200) as u8,
                    2 => ((i / w) / 7 % 2 * 200) as u8,
                    _ => 7,
                };
            }
            let lines = [line("Name", -20.0, 3.0), line("12", 30.0, 30.0), line("الاسم", 1e6, 1e6), line("", 0.0, 0.0), TextLine { bounds: Rect::new(f32::NAN, 1.0, 5.0, 5.0), ..line("Name 5", 0.0, 60.0) }];
            let p = p.planes();
            let field = Rect::new(-9.0, -9.0, 400.0, 400.0);
            switches(&p, &lines, None);
            elements(&p, &lines);
            for l in ["Name", "", "12", "*"] {
                field_for(&p, &lines, l);
            }
            caret(&p, &p, &field);
            marked(&p, &p, &field);
            field_at(&p, &lines, (30.0, 30.0));
            keyboard(&p);
            floating(&p);
            assistive_menu(&p, &p, &lines);
            popup(&p, &lines, None);
            popup(&p, &lines, Some(&p));
            back_arrow(&p, &lines, Some(true));
            for at in [(0.0, 0.0), (w as f32 / 2.0, h as f32 / 2.0), (w as f32, h as f32), (-1.0, 5.0), (f32::NAN, 1.0)] {
                let _ = (picker(&p, &lines, at), slider(&p, at));
            }
            let short = Planes { u: &p.u[..p.u.len() / 2], ..p };
            assert!(w * h < 4 || slider(&short, (1.0, 1.0)).is_err());
        }
    }
}
