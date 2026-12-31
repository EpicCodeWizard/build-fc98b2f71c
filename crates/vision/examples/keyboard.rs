//! Where the on-screen keyboard is on a picture of the phone, in points: `Y HEIGHT`, or `none`. Prints nothing of what
//! it shows and keeps no picture.

mod picture;

fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("keyboard PICTURE")?;
    let pic = picture::Picture::open(&path)?;
    match vision::keyboard(&pic.planes()) {
        Some(r) => {
            let k = vision::point_scale(pic.w as u32, pic.h as u32);
            println!("{:.1} {:.1}", r.y / k, r.h / k);
        }
        None => println!("none"),
    }
    Ok(())
}
