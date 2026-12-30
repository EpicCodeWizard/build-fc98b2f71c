//! The classic (BR/EDR) half of a phone's pairing. iOS makes it by itself after the LE bond; it is
//! read here only to find and remove it. Blocking: call on an MTA thread.

use windows::Devices::Bluetooth::BluetoothDevice;

use crate::devices;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub addr: u64,
    pub name: String,
    pub connected: bool,
}

/// Every paired classic device.
pub fn paired_list() -> windows::core::Result<Vec<Seen>> {
    crate::com::ensure_mta();
    let all = devices::find_all(&BluetoothDevice::GetDeviceSelectorFromPairingState(true)?)?;
    Ok(all
        .iter()
        .filter_map(|d| {
            let dev = devices::open_classic(&d.Id().ok()?).ok()?;
            Some(Seen { addr: dev.BluetoothAddress().ok()?, name: d.Name().map(|n| n.to_string()).unwrap_or_default(), connected: devices::classic_connected(&dev) })
        })
        .collect())
}

/// None: unreadable.
pub fn is_paired(addr: u64) -> Option<bool> {
    crate::com::ensure_mta();
    BluetoothDevice::FromBluetoothAddressAsync(addr).and_then(|op| op.join()).and_then(|d| d.DeviceInformation()).and_then(|i| i.Pairing()).and_then(|p| p.IsPaired()).ok()
}

pub fn unpair(addr: u64) -> windows::core::Result<windows::Devices::Enumeration::DeviceUnpairingResultStatus> {
    let info = BluetoothDevice::FromBluetoothAddressAsync(addr)?.join()?.DeviceInformation()?;
    devices::unpair_info(&info, true)
}
