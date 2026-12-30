//! HID over GATT: this PC as a Bluetooth LE keyboard and pointer (HOGP) on WinRT.

pub mod error;
pub mod report_map;
pub mod touch;
pub mod usage;

pub mod ble;

pub use report_map::{PointerMap, Unicode};
pub use touch::Touch;

/// One input report to notify; `report_id` picks the characteristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedReport {
    pub report_id: u8,
    pub payload: Vec<u8>,
}

/// It may be a key of a passcode.
impl Drop for EncodedReport {
    fn drop(&mut self) {
        winbase::wipe(&mut self.payload);
    }
}

impl EncodedReport {
    pub fn new(report_id: u8, payload: Vec<u8>) -> Self {
        Self { report_id, payload }
    }
}

/// Vendor and product number over Bluetooth. This one is for private tests only and must not be released.
pub const PRODUCT: (u16, u16) = (0x1209, 0x0001);

/// The set of services and report maps a phone sees, told as the product version. Raise it with any
/// change to them: iOS caches both, and a change it doesn't notice needs a new pairing.
/// 1: one service. 2: keyboard and pointer apart. 3: the wheel apart too; taken without pairing again.
pub const LAYOUT: u16 = 3;
/// The same with characters, by where they are declared.
pub const LAYOUT_UNICODE: [u16; 2] = [4, 5];
/// Keyboard and touch screen, without a mouse.
pub const LAYOUT_TOUCH: u16 = 6;

#[derive(Debug, Clone)]
pub struct GattConfig {
    pub pointer: PointerMap,
    pub vid: u16,
    pub pid: u16,
    pub version: u16,
    pub battery_level: u8,
    /// Hold the fastest connection interval while a phone is subscribed.
    pub fast_link: bool,
    /// Keyboard, absolute pointer and wheel as three HID services. False: one combined device.
    pub split: bool,
    /// Characters as well as keys. Only with `split`.
    pub unicode: Unicode,
    /// A touch screen in place of the mouse.
    pub touch: Touch,
}

impl GattConfig {
    /// `version`, or that of the layout with characters or the touch screen.
    pub fn product_version(&self) -> u16 {
        if self.touch != Touch::Off {
            return LAYOUT_TOUCH;
        }
        match self.unicode {
            Unicode::Off => self.version,
            Unicode::Apart => LAYOUT_UNICODE[0],
            Unicode::WithKeyboard => LAYOUT_UNICODE[1],
        }
    }
}

impl Default for GattConfig {
    fn default() -> Self {
        GattConfig { pointer: PointerMap::Absolute, vid: PRODUCT.0, pid: PRODUCT.1, version: LAYOUT, battery_level: 100, fast_link: true, split: true, unicode: Unicode::Off, touch: Touch::Off }
    }
}
