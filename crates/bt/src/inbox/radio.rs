//! What the driver needs of a phone's Bluetooth: the real one here, a simulated one in the tests.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use tokio::sync::mpsc;
use windows::core::{IInspectable, Ref, HSTRING};
use windows::Devices::Bluetooth::GenericAttributeProfile::{GattSession, GattSessionStatus, GattSessionStatusChangedEventArgs};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;

use crate::ams::gatt::{service, AmsClient};
use crate::ams::wire;
use crate::ancs::ancs_ids::uuid;
use crate::ancs::error::{AppError, AppResult};
use crate::ancs::gatt::{AncsClient, Notify, Source};

const DISCOVER: Duration = Duration::from_secs(10);
/// Between looks for a phone that is away; the link coming up wakes it sooner.
const AWAY_RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Service {
    Notifications,
    Media,
}

pub(super) enum Ev {
    Down,
    /// The phone's services changed: what we hold of them may be stale.
    Changed,
    Source(Vec<u8>),
    Data(Vec<u8>),
    Media(Vec<u8>),
    /// The commands the player takes now.
    Commands(Vec<u8>),
}

pub(super) enum Write {
    ControlPoint(Vec<u8>),
    Command(u8),
    Watch(&'static [u8]),
}

pub(super) trait Radio {
    type Link: Link;
    /// Waits until the phone is connected.
    fn open(&mut self) -> impl Future<Output = AppResult<(Self::Link, <Self::Link as Link>::Events)>>;
}

pub(super) trait Events {
    /// Nothing is lost when this is dropped half way.
    fn next(&mut self) -> impl Future<Output = Ev>;
}

pub(super) trait Link {
    type Events: Events;
    fn subscribe(&self, s: Service) -> impl Future<Output = AppResult<()>>;
    /// After [`Ev::Changed`]: it is still the one we subscribed to.
    fn same(&self, s: Service) -> impl Future<Output = bool>;
    /// On the air at once; the future waits for the phone's answer.
    fn write(&self, w: Write) -> impl Future<Output = AppResult<()>>;
    fn whole(&self, entity: u8, attribute: u8) -> impl Future<Output = AppResult<Vec<u8>>>;
}

pub(super) struct Bluetooth(pub HSTRING);

pub(super) struct BluetoothLink {
    device: BluetoothLEDevice,
    session: GattSession,
    ancs: RefCell<Option<Rc<AncsClient>>>,
    /// Where the notification service was in the phone's table. Only looked up when there are two to tell apart.
    ancs_at: Cell<Option<u16>>,
    ams: RefCell<Option<Rc<AmsClient>>>,
    services: RefCell<Option<ServicesWatch>>,
    notes: mpsc::UnboundedSender<Notify>,
    changed: mpsc::UnboundedSender<()>,
    media: mpsc::UnboundedSender<(bool, Vec<u8>)>,
    _link: LinkWatch,
    _session: SessionWatch,
}

pub(super) struct BluetoothEvents {
    link: mpsc::UnboundedReceiver<bool>,
    changed: mpsc::UnboundedReceiver<()>,
    notes: mpsc::UnboundedReceiver<Notify>,
    media: mpsc::UnboundedReceiver<(bool, Vec<u8>)>,
}

impl Radio for Bluetooth {
    type Link = BluetoothLink;

    async fn open(&mut self) -> AppResult<(BluetoothLink, BluetoothEvents)> {
        let device = crate::devices::open_le(&self.0)?;
        let (link_tx, mut link) = mpsc::unbounded_channel();
        let watch = LinkWatch::start(&device, link_tx.clone())?;
        // holding a session is what opens the link and keeps it through discovery
        let session = loop {
            let s = crate::devices::maintained_session(&device, false)?;
            if crate::devices::le_connected(&device) {
                break s;
            }
            let end = tokio::time::Instant::now() + AWAY_RETRY;
            while let Ok(Some(false)) = tokio::time::timeout_at(end, link.recv()).await {}
        };
        while link.try_recv().is_ok() {}
        let session_watch = SessionWatch::start(&session, link_tx)?;
        crate::ancs::timing::begin("ANCS connect");
        let (notes, notes_rx) = mpsc::unbounded_channel();
        let (changed, changed_rx) = mpsc::unbounded_channel();
        let (media, media_rx) = mpsc::unbounded_channel();
        let l = BluetoothLink {
            device,
            session,
            ancs: RefCell::default(),
            ancs_at: Cell::default(),
            ams: RefCell::default(),
            services: RefCell::default(),
            notes,
            changed,
            media,
            _link: watch,
            _session: session_watch,
        };
        Ok((l, BluetoothEvents { link, changed: changed_rx, notes: notes_rx, media: media_rx }))
    }
}

impl Events for BluetoothEvents {
    async fn next(&mut self) -> Ev {
        loop {
            return tokio::select! {
                biased;
                Some(up) = self.link.recv() => {
                    if up { continue }
                    Ev::Down
                }
                Some(()) = self.changed.recv() => Ev::Changed,
                Some(n) = self.notes.recv() => match n.source {
                    Source::NotificationSource => Ev::Source(n.bytes),
                    Source::DataSource => Ev::Data(n.bytes),
                },
                Some((update, b)) = self.media.recv() => if update { Ev::Media(b) } else { Ev::Commands(b) },
                else => Ev::Down,
            };
        }
    }
}

impl Link for BluetoothLink {
    type Events = BluetoothEvents;

    async fn subscribe(&self, s: Service) -> AppResult<()> {
        match s {
            Service::Notifications => {
                let c = AncsClient::discover_and_subscribe(self.device.clone(), Some(self.session.clone()), None, self.notes.clone(), self.changed.clone(), DISCOVER).await?;
                *self.ancs.borrow_mut() = Some(Rc::new(c));
                self.ancs_at.set(None);
            }
            Service::Media => {
                self.ams.borrow_mut().take();
                let tx = self.media.clone();
                let c = AmsClient::subscribe(&self.device, move |update, b| drop(tx.send((update, b)))).await?;
                *self.ams.borrow_mut() = Some(Rc::new(c));
                if self.ancs.borrow().is_some() {
                    // the notifications have a watch of their own
                    self.ancs_at.set(self.at(uuid::ANCS_SERVICE).await);
                } else if self.services.borrow().is_none() {
                    *self.services.borrow_mut() = Some(ServicesWatch::start(&self.device, self.changed.clone())?);
                }
            }
        }
        Ok(())
    }

    async fn same(&self, s: Service) -> bool {
        let (id, had) = match s {
            Service::Notifications => (uuid::ANCS_SERVICE, self.ancs_at.get()),
            Service::Media => (wire::SERVICE, self.ams.borrow().as_ref().map(|a| a.handle())),
        };
        had.is_some() && self.at(id).await == had
    }

    fn write(&self, w: Write) -> impl Future<Output = AppResult<()>> {
        let (ancs, ams) = (self.ancs.borrow().clone(), self.ams.borrow().clone());
        let none = || AppError::Bluetooth("not subscribed".into());
        let (mut started, mut media) = (None, None);
        match w {
            Write::ControlPoint(b) => started = Some(ancs.ok_or_else(none).and_then(|a| a.start_control_point_write(&b))),
            w => media = Some((ams.ok_or_else(none), w)),
        }
        async move {
            match (started, media) {
                (Some(s), _) => s?.answered().await,
                (_, Some((a, Write::Command(c)))) => a?.command(&[c]).await,
                (_, Some((a, Write::Watch(b)))) => a?.watch(b).await,
                _ => Ok(()),
            }
        }
    }

    async fn whole(&self, entity: u8, attribute: u8) -> AppResult<Vec<u8>> {
        let a = self.ams.borrow().clone();
        a.ok_or_else(|| AppError::Bluetooth("not subscribed".into()))?.whole(entity, attribute).await
    }
}

impl BluetoothLink {
    async fn at(&self, id: u128) -> Option<u16> {
        service(&self.device, id, BluetoothCacheMode::Cached).await.ok().flatten()?.AttributeHandle().ok()
    }
}

/// The LE link going up (true) and down.
struct LinkWatch(BluetoothLEDevice, i64);

impl LinkWatch {
    fn start(device: &BluetoothLEDevice, tx: mpsc::UnboundedSender<bool>) -> AppResult<LinkWatch> {
        let token = device.ConnectionStatusChanged(&TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |d: Ref<BluetoothLEDevice>, _| {
            if let Some(d) = d.as_ref() {
                let _ = tx.send(crate::devices::le_connected(d));
            }
            Ok(())
        }))?;
        Ok(LinkWatch(device.clone(), token))
    }
}

impl Drop for LinkWatch {
    fn drop(&mut self) {
        let _ = self.0.RemoveConnectionStatusChanged(self.1);
    }
}

/// Our session closing: notifications stop then, though the HID side may keep the link up.
struct SessionWatch(GattSession, i64);

impl SessionWatch {
    fn start(session: &GattSession, tx: mpsc::UnboundedSender<bool>) -> AppResult<SessionWatch> {
        let token = session.SessionStatusChanged(&TypedEventHandler::<GattSession, GattSessionStatusChangedEventArgs>::new(move |_, a: Ref<GattSessionStatusChangedEventArgs>| {
            if a.as_ref().is_some_and(|a| a.Status() == Ok(GattSessionStatus::Closed)) {
                let _ = tx.send(false);
            }
            Ok(())
        }))?;
        Ok(SessionWatch(session.clone(), token))
    }
}

impl Drop for SessionWatch {
    fn drop(&mut self) {
        let _ = self.0.RemoveSessionStatusChanged(self.1);
    }
}

struct ServicesWatch(BluetoothLEDevice, i64);

impl ServicesWatch {
    fn start(device: &BluetoothLEDevice, tx: mpsc::UnboundedSender<()>) -> AppResult<ServicesWatch> {
        let token = device.GattServicesChanged(&TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(move |_, _| {
            let _ = tx.send(());
            Ok(())
        }))?;
        Ok(ServicesWatch(device.clone(), token))
    }
}

impl Drop for ServicesWatch {
    fn drop(&mut self) {
        let _ = self.0.RemoveGattServicesChanged(self.1);
    }
}
