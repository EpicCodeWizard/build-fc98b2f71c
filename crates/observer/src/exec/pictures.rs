//! Saving the screen to a file, and comparing it with one saved before.

use std::sync::atomic::AtomicU64;

use super::*;
use crate::compare::{Now, Options, Photo, compare};
use crate::saved;

/// Two pictures this far apart have to be alike before the screen counts as at rest.
const REST: Duration = Duration::from_millis(500);

/// What `same_as` may leave aside.
pub(super) struct Leave<'a> {
    pub(super) region: Option<Region>,
    pub(super) ignore: &'a [Region],
    pub(super) most: f32,
}

/// A saved picture as one that the reader takes.
struct Old {
    id: u64,
    at: Instant,
    planes: [Vec<u8>; 3],
    size: (usize, usize),
}

impl Old {
    fn new(p: &Photo) -> Old {
        // from the top, where no camera's pictures are
        static NEXT: AtomicU64 = AtomicU64::new(u64::MAX);
        Old { id: NEXT.fetch_sub(1, Relaxed), at: Instant::now(), planes: p.planes(), size: (p.w, p.h) }
    }
}

impl phone::Picture for Old {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        self.at
    }
    fn planes(&self) -> phone::Planes<'_> {
        let ([y, u, v], (w, h)) = (&self.planes, self.size);
        phone::Planes { y, u, v, stride_y: w, stride_u: w.div_ceil(2), stride_v: w.div_ceil(2), width: w as u32, height: h as u32 }
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&[], 0, 0)
    }
}

/// Our pointer has left its old place and is at the edge by then, in the picture too.
const LEFT: Duration = Duration::from_millis(300);

/// Around the places at the right edge where the pointer is put aside.
fn edge(f: &Frame) -> Rect {
    let (w, h) = (size_of(f).0 as f32, size_of(f).1 as f32);
    let pt = vision::point_scale(w as u32, h as u32);
    Rect::new(w - 14.0 * pt, h * 0.5 - 14.0 * pt, 14.0 * pt, h * 0.05 + 28.0 * pt)
}

impl Exec<'_> {
    /// The screen at rest, with our pointer out of the way: that alone is no movement that `finish` waits for.
    fn bare_view(&mut self) -> Result<Frame> {
        self.finish()?;
        let (start, mut since) = (Instant::now(), Instant::now());
        let mut f = self.now()?;
        while since.elapsed() < LEFT && start.elapsed() < LEFT * 6 {
            self.pump(Duration::from_millis(50))?;
            let g = self.now()?;
            if vision::changed(Thumb::of(&*f), Thumb::of(&*g)) {
                since = Instant::now();
            }
            f = g;
        }
        Ok(f)
    }

    /// The picture as it may leave, and only one that may leave whole.
    fn all_of_it(&mut self, f: Frame) -> Result<Frame> {
        match self.spotlight_part(&f)? {
            Part::All => self.u.presentable(f),
            _ => Err(Error::new(Code::ProtectedScreen, HIDDEN)),
        }
    }

    /// Full size, at rest and without our pointer in the middle of it.
    pub(super) fn save(&mut self, to: &str) -> Result<()> {
        self.finish()?;
        let seen = self.u.privates();
        let f = self.bare_view()?;
        let f = self.all_of_it(f)?;
        let t = Instant::now();
        let said = self.core.save(self.u, &f, to, seen)?;
        self.clock.encode += t.elapsed();
        self.notes.push(said);
        Ok(())
    }

    pub(super) fn same_as(&mut self, file: &str, leave: Leave) -> Result<()> {
        let old = Photo::from_png(&saved::read(file, "png")?)?;
        let (f, first) = (self.bare_view()?, Instant::now());
        let f = self.all_of_it(f)?;
        self.wait(REST.saturating_sub(first.elapsed()))?;
        let g = self.now().and_then(|g| self.u.presentable(g))?;
        let t = Instant::now();
        let (now, later) = (self.u.photo(&f)?, Photo::of(&g.planes())?);
        let before: Frame = Arc::new(Old::new(&old));
        let whole = Rect::new(0.0, 0.0, old.w as f32, old.h as f32);
        let old_lines = self.u.reader().read_area(&before, whole).map_err(crate::unit::unreadable)?;
        let lines = self.lines(&f)?;
        let map = self.map(&f);
        let o = Options { region: leave.region.map(|r| map.native_rect(r)), ignore: leave.ignore.iter().map(|r| map.native_rect(*r)).collect(), most: leave.most, pointer: Some(edge(&f)) };
        let r = compare(&old, &old_lines, &Now { photo: &now, later: &later, lines: &lines }, &o)?;
        self.clock.vision += t.elapsed();
        let words = r.words(|r| map.shown(r));
        if r.holds() {
            self.notes.push(format!("The screen and the saved picture: {words}"));
            return Ok(());
        }
        if let Some(at) = r.worth_seeing() {
            let e = old.beside(&now, at)?;
            self.images.push(crate::screen::image_of(&e.into()));
        }
        Err(Error::new(Code::AssertFailed, format!("The screen and the saved picture: {words}")))
    }
}
