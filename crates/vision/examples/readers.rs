//! Runs every reader on saved pictures and prints what each says, one line of JSON a picture. For pictures of test pages
//! only: the texts on them are in the answer.
//!
//! Reads lines of JSON: `{"pic": path, "before": path?, "labels": [..], "picks": [[x, y]..], "slides": [[x, y]..],
//! "fields": [[x, y]..], "field": [x, y, w, h]?, "rtl": bool?}`, all in pixels. `rtl` is the phone's direction.

mod picture;

use picture::Picture;
use serde_json::{json, Value};
use vision::*;

fn at(v: &Value) -> Option<(f32, f32)> {
    Some((v.get(0)?.as_f64()? as f32, v.get(1)?.as_f64()? as f32))
}

fn list<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}

fn area(r: &Rect) -> Value {
    json!([r.x, r.y, r.w, r.h])
}

fn field(f: &Field) -> Value {
    json!({"at": area(&f.bounds), "place": format!("{:?}", f.place), "text": f.text, "faint": f.faint, "parts": f.parts, "covered": f.covered, "sure": f.sure})
}

fn main() -> Result<(), String> {
    let ocr = std::sync::Arc::new(WindowsOcr::new(&["en-US"])?);
    let reader = Reader::with_engine(ocr.clone());
    for line in std::io::stdin().lines() {
        let q: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let path = q["pic"].as_str().ok_or("no pic")?;
        let pic = Picture::open(path)?;
        let before = q["before"].as_str().map(Picture::open).transpose()?;
        let p = pic.planes();
        let b = before.as_ref().map(|b| b.planes());
        let lines = ocr.read(&p, None);
        let labels: serde_json::Map<String, Value> = list(&q, "labels")
            .filter_map(Value::as_str)
            .map(|l| {
                let v = match field_for(&p, &lines, l) {
                    FieldFor::One(f) => json!({"one": field(&f)}),
                    FieldFor::Several(v) => json!({"several": v.iter().map(field).collect::<Vec<_>>()}),
                    FieldFor::None(why) => json!({"none": why}),
                };
                (l.to_string(), v)
            })
            .collect();
        let picks: Vec<Value> = list(&q, "picks")
            .filter_map(at)
            .map(|a| match picker_again(&p, &lines, a, &|v| reader.read_each(&p, v).unwrap_or_default()) {
                Ok(k) => json!({"at": k.at, "travel": k.travel, "band": area(&k.band), "wheels": k.wheels.iter().map(|w| json!({"value": w.value, "sure": w.sure, "why": w.why, "step": w.step, "endless": w.endless, "box": area(&w.bounds), "rows": w.rows.iter().map(|r| json!([r.by, r.text])).collect::<Vec<_>>()})).collect::<Vec<_>>()}),
                Err(e) => json!({"none": e}),
            })
            .collect();
        let slides: Vec<Value> = list(&q, "slides")
            .filter_map(at)
            .map(|a| match slider(&p, a) {
                Ok(s) => json!({"share": s.share, "within": s.within, "drawn": s.drawn, "upright": s.upright, "knob": s.knob.as_ref().map(area), "track": area(&s.track), "ticks": s.ticks, "sure": s.sure}),
                Err(e) => json!({"none": e.to_string()}),
            })
            .collect();
        let asked = |b: Option<&Planes>| popup(&p, &lines, b).map(|a| json!({"at": area(&a.bounds), "text": a.text, "sure": a.sure, "buttons": a.buttons.iter().map(|b| json!([b.label, area(&b.bounds), b.sure])).collect::<Vec<_>>()}));
        let r = list(&q, "field").filter_map(Value::as_f64).map(|v| v as f32).collect::<Vec<_>>();
        let r = (r.len() == 4).then(|| Rect::new(r[0], r[1], r[2], r[3]));
        let both = |f: fn(&Planes, &Planes, &Rect) -> Option<Rect>| Some(area(&f(b.as_ref()?, &p, r.as_ref()?)?));
        let back = match back_arrow(&p, &lines, q["rtl"].as_bool()) {
            Back::One(a) => json!({"one": area(&a.bounds), "word": a.word}),
            Back::None => json!({"none": true}),
            Back::Unsure(why) => json!({"unsure": why}),
        };
        let out = json!({
            "pic": path,
            "size": [pic.w, pic.h],
            "lines": lines.iter().map(|l| json!([l.text, area(&l.bounds)])).collect::<Vec<_>>(),
            "switches": switches(&p, &lines, q["rtl"].as_bool()).iter().map(|s| json!({"at": area(&s.bounds), "label": s.label, "on": s.on, "why": s.why})).collect::<Vec<_>>(),
            "popup": asked(None),
            "popup2": b.as_ref().and_then(|b| asked(Some(b))),
            "back": back,
            "keyboard": keyboard(&p).as_ref().map(area),
            "floating": floating(&p).map(|f| json!({"at": area(&f.bounds), "sure": f.sure})),
            "labels": labels,
            "picks": picks,
            "slides": slides,
            "fields": list(&q, "fields").filter_map(at).map(|a| field_at(&p, &lines, a).as_ref().map(field)).collect::<Vec<_>>(),
            "caret": both(caret),
            "marked": both(marked),
        });
        println!("{out}");
    }
    Ok(())
}
