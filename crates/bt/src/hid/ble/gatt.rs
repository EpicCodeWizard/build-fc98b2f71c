//! WinRT GATT server: HID Service (HOGP), Device Information, Battery, advertising, notify.
//! Blocking; must run on an MTA thread. The advertised name comes from the system, not `device_name`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;

use tokio::sync::mpsc::UnboundedSender;
use windows::core::{IInspectable, GUID};
use windows::Devices::Bluetooth::BluetoothError;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicProperties, GattCommunicationStatus, GattLocalCharacteristic, GattLocalCharacteristicParameters,
    GattLocalDescriptorParameters, GattLocalService, GattProtectionLevel,
    GattReadRequestedEventArgs, GattServiceProvider, GattServiceProviderAdvertisingParameters, GattSubscribedClient,
    GattWriteRequestedEventArgs,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

use super::link::LinkCmd;
use super::{GattEvent, Subscriber};
use crate::hid::error::{BleHidError, Result};
use crate::hid::report_map;
use crate::hid::touch;
use crate::hid::usage::*;
use crate::hid::{EncodedReport, GattConfig, PointerMap, Touch, Unicode};

/// Base Bluetooth UUID: 0000xxxx-0000-1000-8000-00805F9B34FB.
fn uuid16(x: u16) -> GUID {
    GUID::from_values(x as u32, 0x0000, 0x1000, [0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB])
}

fn to_ibuffer(bytes: &[u8]) -> Result<IBuffer> {
    Ok(crate::com::buffer_from_bytes(bytes)?)
}

/// windows::core::Result variant for use inside event-handler closures.
fn to_ibuffer_core(bytes: &[u8]) -> windows::core::Result<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

const PROP_READ: GattCharacteristicProperties = GattCharacteristicProperties::Read;
const PROP_NOTIFY: GattCharacteristicProperties = GattCharacteristicProperties::Notify;
const PROP_WRITE_NR: GattCharacteristicProperties = GattCharacteristicProperties::WriteWithoutResponse;
const PROP_WRITE: GattCharacteristicProperties = GattCharacteristicProperties::Write;

/// What the stack said about one notification to one phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub ok: bool,
    pub status: String,
}

/// Lives entirely on one WinRT thread.
pub struct GattServer {
    hid_provider: GattServiceProvider,
    pointer_provider: Option<GattServiceProvider>,
    wheel_provider: Option<GattServiceProvider>,
    unicode_provider: Option<GattServiceProvider>,
    dis_provider: Option<GattServiceProvider>,
    battery_provider: Option<GattServiceProvider>,
    /// The input reports by id.
    reports: Vec<(u8, GattLocalCharacteristic)>,
    battery_level: Option<GattLocalCharacteristic>,
    /// Their handlers hold all of them, and so themselves, until they are taken off.
    watched: Vec<(GattLocalCharacteristic, i64)>,
}

impl GattServer {
    pub fn start(config: &GattConfig, events: UnboundedSender<GattEvent>, link_tx: Option<std_mpsc::Sender<LinkCmd>>) -> Result<Self> {
        // one service for keys and fingers, whatever `split` says
        let touch = config.touch == Touch::NoMouse;
        let split = config.split && !touch;
        let (mut keys_map, pointer_map) = if touch {
            (report_map::keyboard(), None)
        } else if split {
            (report_map::keyboard(), Some(report_map::pointer(config.pointer)))
        } else {
            (report_map::build(config.pointer), None)
        };
        let unicode = if split { config.unicode } else { Unicode::Off };
        if unicode == Unicode::WithKeyboard {
            keys_map.extend(report_map::unicode());
        }
        if touch {
            keys_map.extend(touch::map());
        }
        let hid_provider = create_hid_provider(&keys_map, &events)?;
        let hid = hid_provider.Service()?;
        let pointer_provider = pointer_map.map(|m| create_hid_provider(&m, &events)).transpose()?;
        let pointer = match &pointer_provider {
            Some(p) => p.Service()?,
            None => hid.clone(),
        };

        // encrypted: HOGP needs a bonded link, iOS refuses HID otherwise
        let mut reports = vec![(REPORT_ID_KEYBOARD, create_report_char(&hid, REPORT_ID_KEYBOARD, &[0u8; report_map::KEYBOARD_REPORT_LEN])?)];
        if !touch {
            reports.push((REPORT_ID_MOUSE, create_report_char(&pointer, REPORT_ID_MOUSE, &[0u8; report_map::MOUSE_REPORT_LEN])?));
        }
        if !touch && config.pointer == PointerMap::AbsolutePlusRelative {
            reports.push((REPORT_ID_RELATIVE, create_report_char(&pointer, REPORT_ID_RELATIVE, &[0u8; report_map::MOUSE_REPORT_LEN])?));
        }
        let mut wheel_provider = None;
        if split && config.pointer == PointerMap::Absolute {
            let p = create_hid_provider(&report_map::relative(), &events)?;
            reports.push((REPORT_ID_RELATIVE, create_report_char(&p.Service()?, REPORT_ID_RELATIVE, &[0u8; report_map::MOUSE_REPORT_LEN])?));
            wheel_provider = Some(p);
        }
        let mut unicode_provider = None;
        if unicode != Unicode::Off {
            let service = if unicode == Unicode::Apart {
                unicode_provider.insert(create_hid_provider(&report_map::unicode(), &events)?).Service()?
            } else {
                hid.clone()
            };
            reports.push((REPORT_ID_UNICODE, create_report_char(&service, REPORT_ID_UNICODE, &[0u8; report_map::UNICODE_REPORT_LEN])?));
        }
        if touch {
            reports.push((REPORT_ID_TOUCH, create_report_char(&hid, REPORT_ID_TOUCH, &[0u8; touch::TOUCH_REPORT_LEN])?));
        }
        // the LED output report the map declares on ID 1: HOGP wants a Report characteristic for
        // every report in the map, and iOS writes Caps Lock state here when it takes a keyboard
        create_output_report_char(&hid, REPORT_ID_KEYBOARD)?;
        reports.push((REPORT_ID_CONSUMER, create_report_char(&hid, REPORT_ID_CONSUMER, &[0u8; report_map::CONSUMER_REPORT_LEN])?));

        // boot reports for boot-protocol hosts (TVs / BIOS)
        let boot_kbd = create_char(
            &hid,
            UUID_BOOT_KEYBOARD_INPUT,
            PROP_READ | PROP_NOTIFY,
            GattProtectionLevel::EncryptionRequired,
            Some(&[0u8; report_map::BOOT_KEYBOARD_REPORT_LEN]),
        )?;
        let boot_kbd_out = create_char(
            &hid,
            UUID_BOOT_KEYBOARD_OUTPUT,
            PROP_READ | PROP_WRITE_NR,
            GattProtectionLevel::EncryptionRequired,
            Some(&[0u8]),
        )?;
        register_write_sink(&boot_kbd_out, "Boot Keyboard Output")?;
        let watched: Vec<(u8, GattLocalCharacteristic)> = reports.iter().cloned().chain([(0, boot_kbd)]).collect();
        let watched = register_subscribe_watch_all(&watched, events, link_tx)?;

        // DIS and Battery are best effort: Windows may reserve them (DisabledByPolicy)
        let dis_provider = match build_dis(config) {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::warn!("Device Information Service unavailable ({e}); continuing without it (Windows publishes a system DIS)");
                None
            }
        };

        let (battery_provider, battery_level) = match build_battery(config) {
            Ok((p, level)) => (Some(p), Some(level)),
            Err(e) => {
                tracing::warn!("Battery Service unavailable ({e}); continuing without it");
                (None, None)
            }
        };

        // the others first: the keyboard's advertisement is the one that stays on the air
        for p in unicode_provider.iter().chain(&wheel_provider).chain(&pointer_provider) {
            start_advertising(p, false)?;
        }
        start_advertising(&hid_provider, true)?;
        if let Some(p) = &dis_provider {
            let _ = start_advertising(p, false);
        }
        if let Some(p) = &battery_provider {
            let _ = start_advertising(p, false);
        }
        tracing::info!("GATT HID server advertising (service 0x1812); waiting for a central to connect + subscribe");

        Ok(Self { hid_provider, pointer_provider, wheel_provider, unicode_provider, dis_provider, battery_provider, reports, battery_level, watched })
    }

    /// Sends one report to one subscribed phone (its Windows device id), never to the others.
    /// `join` returns once the stack took it, about one connection interval when busy.
    pub fn notify(&self, client: &str, report: &EncodedReport) -> Result<Delivery> {
        let not = |status: &str| Ok(Delivery { ok: false, status: status.into() });
        let Some((_, ch)) = self.reports.iter().find(|(id, _)| *id == report.report_id) else {
            return not("no such report in this map");
        };
        let Some(c) = ch.SubscribedClients()?.into_iter().find(|c| client_id(c).as_deref() == Some(client)) else {
            return not("the phone is not subscribed to this report");
        };
        let r = ch.NotifyValueForSubscribedClientAsync(&to_ibuffer(&report.payload)?, &c)?.join()?;
        let status = r.Status()?;
        let mut text = format!("{status:?}");
        if let Ok(p) = r.ProtocolError().and_then(|p| p.Value()) {
            text += &format!(" (protocol error {p:#04x})");
        }
        Ok(Delivery { ok: status == GattCommunicationStatus::Success, status: text })
    }

    /// No-op if the Battery Service could not be published.
    pub fn set_battery(&self, level: u8) -> Result<()> {
        if let Some(ch) = &self.battery_level {
            let buf = to_ibuffer(&[level.min(100)])?;
            ch.NotifyValueAsync(&buf)?.join()?;
        }
        Ok(())
    }

    pub fn stop(&self) {
        for (ch, token) in &self.watched {
            let _ = ch.RemoveSubscribedClientsChanged(*token);
        }
        let _ = self.hid_provider.StopAdvertising();
        for p in self.unicode_provider.iter().chain(&self.wheel_provider).chain(&self.pointer_provider) {
            let _ = p.StopAdvertising();
        }
        if let Some(p) = &self.dis_provider {
            let _ = p.StopAdvertising();
        }
        if let Some(p) = &self.battery_provider {
            let _ = p.StopAdvertising();
        }
    }
}

/// One HID service with what every one needs besides its reports.
fn create_hid_provider(report_map: &[u8], events: &UnboundedSender<GattEvent>) -> Result<GattServiceProvider> {
    let provider = create_provider(UUID_HID_SERVICE)?;
    let hid = provider.Service()?;
    // HID Information: bcdHID=0x0101, country=0, flags=0x02 (NormallyConnectable)
    create_char_read_logged(
        &hid,
        UUID_HID_INFORMATION,
        PROP_READ,
        GattProtectionLevel::Plain,
        vec![0x01, 0x01, 0x00, 0x02],
        "HID Information",
        Some(events.clone()),
    )?;
    // plain: an encrypted map makes iOS start its own pairing, which collides with the PC's
    create_char_read_logged(&hid, UUID_REPORT_MAP, PROP_READ, GattProtectionLevel::Plain, report_map.to_vec(), "Report Map", None)?;
    let ctrl = create_static_char(&hid, UUID_HID_CONTROL_POINT, PROP_WRITE_NR, &[0x00])?;
    register_write_sink(&ctrl, "HID Control Point")?;
    // starts in report protocol; the host may write boot
    let proto = create_char_read_logged(
        &hid,
        UUID_PROTOCOL_MODE,
        PROP_READ | PROP_WRITE_NR,
        GattProtectionLevel::Plain,
        vec![0x01],
        "Protocol Mode",
        None,
    )?;
    register_write_sink(&proto, "Protocol Mode")?;
    Ok(provider)
}

fn build_dis(config: &GattConfig) -> Result<GattServiceProvider> {
    let dis_provider = create_provider(UUID_DEVICE_INFORMATION_SERVICE)?;
    let dis = dis_provider.Service()?;
    let mut pnp = Vec::with_capacity(7);
    pnp.push(0x02u8); // USB Implementer's Forum
    pnp.extend_from_slice(&config.vid.to_le_bytes());
    pnp.extend_from_slice(&config.pid.to_le_bytes());
    pnp.extend_from_slice(&config.product_version().to_le_bytes());
    create_static_char(&dis, UUID_PNP_ID, PROP_READ, &pnp)?;
    create_static_char(&dis, UUID_MANUFACTURER_NAME, PROP_READ, b"iphone-mcp")?;
    create_static_char(&dis, UUID_MODEL_NUMBER, PROP_READ, b"iphone-mcp")?;
    Ok(dis_provider)
}

fn build_battery(config: &GattConfig) -> Result<(GattServiceProvider, GattLocalCharacteristic)> {
    let battery_provider = create_provider(UUID_BATTERY_SERVICE)?;
    let bat = battery_provider.Service()?;
    let battery_level = create_char(
        &bat,
        UUID_BATTERY_LEVEL,
        PROP_READ | PROP_NOTIFY,
        GattProtectionLevel::Plain,
        Some(&[config.battery_level.min(100)]),
    )?;
    Ok((battery_provider, battery_level))
}

fn create_provider(service_uuid: u16) -> Result<GattServiceProvider> {
    let result = GattServiceProvider::CreateAsync(uuid16(service_uuid))?.join()?;
    if result.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!(
            "CreateAsync(service {service_uuid:#06x}) -> {:?}",
            result.Error()?
        )));
    }
    Ok(result.ServiceProvider()?)
}

fn create_char(
    service: &GattLocalService,
    uuid: u16,
    props: GattCharacteristicProperties,
    read_protection: GattProtectionLevel,
    static_value: Option<&[u8]>,
) -> Result<GattLocalCharacteristic> {
    let params = GattLocalCharacteristicParameters::new()?;
    params.SetCharacteristicProperties(props)?;
    params.SetReadProtectionLevel(read_protection)?;
    if let Some(v) = static_value {
        params.SetStaticValue(&to_ibuffer(v)?)?;
    }
    let result = service.CreateCharacteristicAsync(uuid16(uuid), &params)?.join()?;
    if result.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!(
            "CreateCharacteristicAsync({uuid:#06x}) -> {:?}",
            result.Error()?
        )));
    }
    Ok(result.Characteristic()?)
}

fn create_static_char(
    service: &GattLocalService,
    uuid: u16,
    props: GattCharacteristicProperties,
    value: &[u8],
) -> Result<GattLocalCharacteristic> {
    create_char(service, uuid, props, GattProtectionLevel::Plain, Some(value))
}

/// No static value: reads go through a logged handler so a host's HID discovery shows at `-vv`.
fn create_char_read_logged(
    service: &GattLocalService,
    uuid: u16,
    props: GattCharacteristicProperties,
    read_protection: GattProtectionLevel,
    value: Vec<u8>,
    label: &'static str,
    reader: Option<UnboundedSender<GattEvent>>,
) -> Result<GattLocalCharacteristic> {
    let params = GattLocalCharacteristicParameters::new()?;
    params.SetCharacteristicProperties(props)?;
    params.SetReadProtectionLevel(read_protection)?;
    let result = service.CreateCharacteristicAsync(uuid16(uuid), &params)?.join()?;
    if result.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!(
            "CreateCharacteristicAsync({uuid:#06x}) -> {:?}",
            result.Error()?
        )));
    }
    let ch = result.Characteristic()?;
    ch.ReadRequested(&TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, GattLocalCharacteristic>,
              args: windows::core::Ref<'_, GattReadRequestedEventArgs>|
              -> windows::core::Result<()> {
            if let Some(args) = args.as_ref() {
                let deferral = args.GetDeferral();
                if let Some(tx) = &reader {
                    if let Ok(id) = args.Session().and_then(|s| s.DeviceId()).and_then(|d| d.Id()) {
                        let (go, held) = std_mpsc::channel();
                        let _ = tx.send(GattEvent::Reading { device_id: id.to_string_lossy(), go });
                        // ATT gives up after 30 s
                        let _ = held.recv_timeout(std::time::Duration::from_secs(25));
                    }
                }
                if let Ok(req) = args.GetRequestAsync()?.join() {
                    let offset = req.Offset().unwrap_or(0) as usize;
                    let slice: &[u8] = if offset < value.len() { &value[offset..] } else { &[] };
                    tracing::info!("[GATT] READ  {label} (offset {offset}, {} bytes) \u{2190} host is discovering our HID service", slice.len());
                    let buf = to_ibuffer_core(slice)?;
                    let _ = req.RespondWithValue(&buf);
                }
                if let Ok(d) = deferral {
                    let _ = d.Complete();
                }
            }
            Ok(())
        },
    ))?;
    Ok(ch)
}

/// Input Report with a Report Reference [id, Input]. The stack adds the CCCD; never create it.
fn create_report_char(
    service: &GattLocalService,
    report_id: u8,
    initial: &[u8],
) -> Result<GattLocalCharacteristic> {
    let ch = create_char(
        service,
        UUID_REPORT,
        PROP_READ | PROP_NOTIFY,
        GattProtectionLevel::EncryptionRequired,
        Some(initial),
    )?;

    let dp = GattLocalDescriptorParameters::new()?;
    dp.SetStaticValue(&to_ibuffer(&[report_id, REPORT_TYPE_INPUT])?)?;
    let dres = ch.CreateDescriptorAsync(uuid16(UUID_REPORT_REFERENCE), &dp)?.join()?;
    if dres.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!(
            "report-reference descriptor -> {:?}",
            dres.Error()?
        )));
    }
    Ok(ch)
}

/// Output Report [id, Output]: encrypted read and write (with and without response).
fn create_output_report_char(service: &GattLocalService, report_id: u8) -> Result<GattLocalCharacteristic> {
    let params = GattLocalCharacteristicParameters::new()?;
    params.SetCharacteristicProperties(PROP_READ | PROP_WRITE | PROP_WRITE_NR)?;
    params.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    params.SetWriteProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    let result = service.CreateCharacteristicAsync(uuid16(UUID_REPORT), &params)?.join()?;
    if result.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!("output report -> {:?}", result.Error()?)));
    }
    let ch = result.Characteristic()?;
    let dp = GattLocalDescriptorParameters::new()?;
    dp.SetStaticValue(&to_ibuffer(&[report_id, REPORT_TYPE_OUTPUT])?)?;
    let dres = ch.CreateDescriptorAsync(uuid16(UUID_REPORT_REFERENCE), &dp)?.join()?;
    if dres.Error()? != BluetoothError::Success {
        return Err(BleHidError::Gatt(format!("output report reference -> {:?}", dres.Error()?)));
    }
    // the LEDs: nothing lights here, the value is only kept for the host to read back
    let leds = Arc::new(AtomicU8::new(0));
    let read_leds = leds.clone();
    ch.ReadRequested(&TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, GattLocalCharacteristic>,
              args: windows::core::Ref<'_, GattReadRequestedEventArgs>|
              -> windows::core::Result<()> {
            if let Some(args) = args.as_ref() {
                let deferral = args.GetDeferral();
                if let Ok(req) = args.GetRequestAsync()?.join() {
                    let _ = req.RespondWithValue(&to_ibuffer_core(&[read_leds.load(Ordering::Relaxed)])?);
                }
                if let Ok(d) = deferral {
                    let _ = d.Complete();
                }
            }
            Ok(())
        },
    ))?;
    ch.WriteRequested(&TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, GattLocalCharacteristic>,
              args: windows::core::Ref<'_, GattWriteRequestedEventArgs>|
              -> windows::core::Result<()> {
            if let Some(args) = args.as_ref() {
                let deferral = args.GetDeferral();
                if let Ok(req) = args.GetRequestAsync()?.join() {
                    let byte = req
                        .Value()
                        .and_then(|b| DataReader::FromBuffer(&b))
                        .and_then(|r| r.ReadByte())
                        .unwrap_or(0);
                    leds.store(byte, Ordering::Relaxed);
                    tracing::info!("[GATT] WRITE keyboard LEDs = {byte:#04x}");
                    // answered for both write kinds; the stack ignores it for write without response
                    let _ = req.Respond();
                }
                if let Ok(d) = deferral {
                    let _ = d.Complete();
                }
            }
            Ok(())
        },
    ))?;
    Ok(ch)
}

fn start_advertising(provider: &GattServiceProvider, discoverable: bool) -> Result<()> {
    let params = GattServiceProviderAdvertisingParameters::new()?;
    params.SetIsConnectable(true)?;
    params.SetIsDiscoverable(discoverable)?;
    provider.StartAdvertisingWithParameters(&params)?;
    Ok(())
}

/// Accepts and logs writes (Protocol Mode, HID Control Point, boot keyboard LEDs).
fn register_write_sink(ch: &GattLocalCharacteristic, label: &'static str) -> Result<()> {
    ch.WriteRequested(&TypedEventHandler::new(
        move |_sender: windows::core::Ref<'_, GattLocalCharacteristic>,
              args: windows::core::Ref<'_, GattWriteRequestedEventArgs>|
              -> windows::core::Result<()> {
            if let Some(args) = args.as_ref() {
                let deferral = args.GetDeferral();
                if let Ok(req) = args.GetRequestAsync()?.join() {
                    tracing::info!("[GATT] WRITE {label} \u{2190} host wrote (HID setup in progress)");
                    // a write with response that is never answered stalls the host's setup
                    let _ = req.Respond();
                }
                if let Ok(d) = deferral {
                    let _ = d.Complete();
                }
            }
            Ok(())
        },
    ))?;
    Ok(())
}

/// On any subscription change: tell the link tuner and report who is subscribed to what.
fn register_subscribe_watch_all(
    watched: &[(u8, GattLocalCharacteristic)],
    events: UnboundedSender<GattEvent>,
    link_tx: Option<std_mpsc::Sender<LinkCmd>>,
) -> Result<Vec<(GattLocalCharacteristic, i64)>> {
    let mut tokens = Vec::new();
    for (_, ch) in watched {
        let (all, events, link_tx) = (watched.to_vec(), events.clone(), link_tx.clone());
        let token = ch.SubscribedClientsChanged(&TypedEventHandler::new(
            move |_: windows::core::Ref<'_, GattLocalCharacteristic>, _: windows::core::Ref<'_, IInspectable>| -> windows::core::Result<()> {
                let subs = subscribers(&all);
                if let Some(tx) = &link_tx {
                    let _ = tx.send(LinkCmd::Clients(subs.iter().map(|s| s.device_id.clone()).collect()));
                }
                let _ = events.send(GattEvent::Subscribers(subs));
                Ok(())
            },
        ))?;
        tokens.push((ch.clone(), token));
    }
    Ok(tokens)
}

fn client_id(c: &GattSubscribedClient) -> Option<String> {
    c.Session().and_then(|s| s.DeviceId()).and_then(|d| d.Id()).ok().map(|id| id.to_string_lossy())
}

/// Each subscribed phone once, with the report ids it listens to (0: the boot keyboard).
fn subscribers(chars: &[(u8, GattLocalCharacteristic)]) -> Vec<Subscriber> {
    let mut out: Vec<Subscriber> = Vec::new();
    for (rid, ch) in chars {
        let Ok(clients) = ch.SubscribedClients() else { continue };
        for id in clients.into_iter().filter_map(|c| client_id(&c)) {
            match out.iter_mut().find(|s| s.device_id == id) {
                Some(s) => s.reports.push(*rid),
                None => out.push(Subscriber { device_id: id, reports: vec![*rid] }),
            }
        }
    }
    out
}
