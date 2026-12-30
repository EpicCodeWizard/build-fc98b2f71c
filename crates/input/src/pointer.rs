//! Pointer reports: `[buttons][x: u16 or i16 LE][y: u16 or i16 LE][wheel: i8][pan: i8]`.

use bt::hid::report_map::ABS_MAX;
use bt::hid::usage::{REPORT_ID_MOUSE, REPORT_ID_RELATIVE};
use bt::hid::EncodedReport;

pub const LEFT: u8 = 1;

fn payload(buttons: u8, x: [u8; 2], y: [u8; 2], wheel: i8, pan: i8) -> Vec<u8> {
    vec![buttons, x[0], x[1], y[0], y[1], wheel as u8, pan as u8]
}

/// `x` and `y` are fractions of the screen (0 to 1), clamped.
pub fn absolute(buttons: u8, x: f64, y: f64, wheel: i8, pan: i8) -> EncodedReport {
    let q = |v: f64| ((v.clamp(0.0, 1.0) * ABS_MAX as f64).round() as u16).to_le_bytes();
    EncodedReport::new(REPORT_ID_MOUSE, payload(buttons, q(x), q(y), wheel, pan))
}

/// `beside_absolute`: the relative mouse on its own report ID next to an absolute pointer.
pub fn relative(beside_absolute: bool, buttons: u8, dx: i16, dy: i16, wheel: i8, pan: i8) -> EncodedReport {
    let id = if beside_absolute { REPORT_ID_RELATIVE } else { REPORT_ID_MOUSE };
    EncodedReport::new(id, payload(buttons, dx.to_le_bytes(), dy.to_le_bytes(), wheel, pan))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_and_clamping() {
        assert_eq!(absolute(1, 0.0, 1.0, 0, 0).payload, [1, 0, 0, 0xFF, 0x7F, 0, 0]);
        assert_eq!(absolute(0, -3.0, 9.0, -1, 1).payload, [0, 0, 0, 0xFF, 0x7F, 0xFF, 1]);
        assert_eq!(relative(true, 0, -2, 300, 0, 0).payload, [0, 0xFE, 0xFF, 0x2C, 0x01, 0, 0]);
        assert_eq!(relative(true, 0, 0, 0, 0, 0).report_id, REPORT_ID_RELATIVE);
    }
}
