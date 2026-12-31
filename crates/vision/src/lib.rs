//! What a picture of the phone says. Pure CPU work on [`phone::Planes`] and [`phone::Picture`]:
//! no phone, no threads of its own besides the OCR workers.
//!
//! Every coordinate is a native picture pixel, from the top left. Sizes are judged in points, with the
//! scale taken from the picture ([`point_scale`]), so any iPhone and either orientation works.

#![deny(unsafe_op_in_unsafe_fn)]

mod arrow;
mod assist;
mod chevron;
mod blobs;
mod card;
mod boxes;
mod diff;
mod direction;
#[cfg(test)]
mod draw;
mod elements;
mod encode;
mod fields;
mod find;
mod geom;
#[cfg(test)]
mod hard;
mod look;
mod ocr;
mod plane;
mod pointer;
mod recognise;
mod slider;
mod switch;
mod system;
#[cfg(test)]
mod synth;
mod template;
mod wheel;

pub use arrow::{back_arrow, Arrow, Back};
pub use assist::{assistive_menu, floating, menu_panel, Floating, Menu};
pub use boxes::{popup, Popup, PopupButton};
pub use card::{find_copy, tells, Copy};
pub use chevron::{arrows, is_red, Chevron};
pub use diff::{changed, changed_boxes, changed_in, is_black, make_thumb, still, untouched, Stability, Thumb, Tints};
pub use direction::right_to_left;
pub use elements::{elements, elements_in, Element, ElementKind};
pub use encode::{fit, Encoded, Encoder, DEFAULT_LONG_EDGE, DEFAULT_QUALITY};
pub use fields::{caret, field_at, field_for, keyboard, marked, Field, FieldFor, Place};
pub use find::{find, find_all, plain_text, reading_order, similarity, Found, Match, TextQuery};
pub use geom::{point_scale, Rect};
pub use ocr::{Ocr, Reader, TextLine, WindowsOcr, Word};
#[doc(hidden)]
pub use ocr::Tune;
pub use phone::Planes;
pub use pointer::{find_assistive_button, find_pointer, Disc};
pub use recognise::{assistive_touch_page, is_lock_screen, AssistiveTouchPage};
pub use slider::{slider, Slider};
pub use switch::{switches, Switch};
pub use system::{big_clock, card_edge, clock_stays, front_card_shows, lone_clock, measures, small_clock, smaller, switcher, unseen_cards, wide_field};
pub use template::{Hit, Template};
pub use wheel::{picker, picker_again, Picker, Wheel, WheelRow};
