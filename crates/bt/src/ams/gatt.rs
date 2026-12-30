//! AMS GATT client: finds the service, subscribes, writes commands. Never run against a phone yet.

use std::time::Duration;

use windows::core::GUID;
use windows::Devices::Bluetooth::GenericAttributeProfile::{GattCharacteristic, GattCommunicationStatus, GattDeviceService};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothLEDevice};

use super::wire;
use crate::ancs::error::{AppError, AppResult};
use crate::ancs::gatt::{within, write_result, AncsClient};
use crate::com::{buffer_from_bytes, bytes_from_buffer};

/// Shorter than for ANCS: whoever waits here holds up the notifications.
const LIMIT: Duration = Duration::from_secs(4);

pub struct AmsClient {
    handle: u16,
    command: GattCharacteristic,
    update: GattCharacteristic,
    /// Optional, says Apple: only for values that came cut off.
    attribute: Option<GattCharacteristic>,
    tokens: Vec<(GattCharacteristic, i64)>,
}

fn missing(what: &str) -> AppError {
    AppError::Bluetooth(format!("the phone has no {what}"))
}

pub(crate) async fn service(device: &BluetoothLEDevice, id: u128, mode: BluetoothCacheMode) -> AppResult<Option<GattDeviceService>> {
    let r = within(device.GetGattServicesForUuidWithCacheModeAsync(GUID::from_u128(id), mode)?, LIMIT, "service lookup").await?;
    if r.Status()? != GattCommunicationStatus::Success {
        return Err(AppError::Bluetooth(format!("service lookup failed (status {:?})", r.Status()?)));
    }
    let all = r.Services()?;
    Ok(if all.Size()? > 0 { Some(all.GetAt(0)?) } else { None })
}

impl AmsClient {
    /// `on(true, ..)`: an entity update. `on(false, ..)`: the commands the player takes now.
    pub async fn subscribe(device: &BluetoothLEDevice, on: impl Fn(bool, Vec<u8>) + Clone + Send + Sync + 'static) -> AppResult<AmsClient> {
        // the phone doesn't always have it. Once in Windows' memory, once on the air
        let s = match service(device, wire::SERVICE, BluetoothCacheMode::Cached).await {
            Ok(Some(s)) => s,
            _ => service(device, wire::SERVICE, BluetoothCacheMode::Uncached).await?.ok_or_else(|| missing("media service"))?,
        };
        let mut found = [const { None }; 3];
        for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
            let r = within(s.GetCharacteristicsWithCacheModeAsync(mode)?, LIMIT, "AMS characteristics").await?;
            if r.Status()? != GattCommunicationStatus::Success {
                continue;
            }
            let all = r.Characteristics()?;
            for c in (0..all.Size()?).filter_map(|i| all.GetAt(i).ok()) {
                let id = c.Uuid()?.to_u128();
                if let Some(i) = [wire::REMOTE_COMMAND, wire::ENTITY_UPDATE, wire::ENTITY_ATTRIBUTE].iter().position(|u| *u == id) {
                    found[i].get_or_insert(c);
                }
            }
            if found[..2].iter().all(Option::is_some) {
                break;
            }
        }
        let [command, update, attribute] = found;
        let (command, update) = (command.ok_or_else(|| missing("remote command"))?, update.ok_or_else(|| missing("entity update"))?);
        let mut me = AmsClient { handle: s.AttributeHandle()?, command: command.clone(), update: update.clone(), attribute, tokens: Vec::new() };
        for (c, is_update) in [(update, true), (command, false)] {
            let on = on.clone();
            let sub = AncsClient::start_subscribe_with(&c, move |b, _| on(is_update, b))?;
            match AncsClient::finish_subscribe(&c, sub).await {
                Ok(t) => me.tokens.push((c, t)),
                Err(e) if is_update => return Err(e),
                // it only tells what the player can do
                Err(_) => {}
            }
        }
        Ok(me)
    }

    /// Where the service was in the phone's table: it is another one if that changed.
    pub fn handle(&self) -> u16 {
        self.handle
    }

    pub async fn command(&self, b: &[u8]) -> AppResult<()> {
        put(&self.command, b, "Remote Command").await
    }

    pub async fn watch(&self, b: &[u8]) -> AppResult<()> {
        put(&self.update, b, "Entity Update").await
    }

    /// A value that came cut off.
    pub async fn whole(&self, entity: u8, attribute: u8) -> AppResult<Vec<u8>> {
        let c = self.attribute.as_ref().ok_or_else(|| missing("entity attribute"))?;
        put(c, &[entity, attribute], "Entity Attribute").await?;
        let r = within(c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?, LIMIT, "Entity Attribute read").await?;
        if r.Status()? != GattCommunicationStatus::Success {
            return Err(AppError::Bluetooth("Entity Attribute read failed".into()));
        }
        Ok(bytes_from_buffer(&r.Value()?)?)
    }
}

async fn put(c: &GattCharacteristic, b: &[u8], what: &str) -> AppResult<()> {
    write_result(&within(c.WriteValueWithResultAsync(&buffer_from_bytes(b)?)?, LIMIT, what).await?, what)
}

impl Drop for AmsClient {
    fn drop(&mut self) {
        for (c, t) in &self.tokens {
            let _ = c.RemoveValueChanged(*t);
        }
    }
}
