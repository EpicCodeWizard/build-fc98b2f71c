//! Actions that have a form and nothing behind it. `Call::planned` refuses them before a phone is looked for, so none of
//! this runs. Whoever builds one takes its line out here and in `proto::planned`.

use super::*;

pub(super) fn not_built(a: &Do) -> Error {
    Error::not_built(&format!("`{}`", plan::name(a)))
}

macro_rules! planned {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        impl Exec<'_> {
            $(pub(super) fn $name(&mut self, $($arg: $ty),*) -> Result<()> {
                $(let _ = $arg;)*
                Err(Error::not_built(concat!("`", stringify!($name), "`")))
            })*
        }
    };
}

planned! {
    // P8
    reveal(target: &Target, side: Side, most: Duration);
    choose(target: &Target, path: &[String], hold: bool, most: Duration);
    pick(target: &Target, value: Option<&str>, by: Option<i32>, most: Duration);
    set_slider(target: &Target, share: f32, a: &Action);
}
