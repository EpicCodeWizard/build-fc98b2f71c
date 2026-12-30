//! From an unplugged phone to a ready one, derived from live checks each time. Each step says in plain words what the
//! user has to do; everything else the PC does by itself.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use phone::{Frame, Hands, Switch, VideoState};
use proto::*;
use vision::{AssistiveTouchPage, Template, Thumb};

use crate::host::{Kept, Link, Radio, Seen, Shows, Trusting};
use crate::question::Question;
use crate::switches;
use crate::unit::Unit;
use crate::{Ask, Core, lock, paused};

/// iOS shows its own pairing prompt for 30 s; a pairing is not dead before that.
const PROMPT: Duration = Duration::from_secs(32);
/// How long a phone gets to listen again after our side was restarted. It took about 1 s on one phone.
const RECONNECT: Duration = Duration::from_secs(8);

pub(crate) const LEFT_OVER: &str = "An earlier run left the phone on this program's USB driver. It works as it is. To have it returned to Apple's driver at the end, Windows has to ask for administrator permission once: when the user agrees, call `setup` with action `next` and `confirm: true`.";
const PLUG_IN: &str = "Connect the iPhone to this PC with a data cable (not a charge-only one) and unlock it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    PlugIn,
    /// The user chose Wi-Fi, and nothing arrives yet.
    Mirror,
    InUse,
    Trust,
    Driver,
    AppleMode,
    Video,
    Unlock,
    Radio(Radio),
    Pair,
    Listen,
    PointerTest,
    Dialog,
    Unclear,
    AssistiveTouch,
}

#[derive(Default)]
pub struct Progress {
    /// The step the user was told last. Only then is it worth waiting for.
    told: Option<Step>,
    /// The pointer test ran and nothing moved.
    no_pointer: bool,
    /// It showed something, but not enough to be sure.
    unclear: bool,
    /// A question covers the phone's screen.
    dialog: bool,
    /// The pointer test found a lock screen.
    locked: bool,
    /// The screen before AssistiveTouch was on, to spot its button by.
    before: Option<Frame>,
    /// How far the repair got.
    repair: u8,
    /// Records were cleared once this session.
    cleared: bool,
    waiting_since: Option<Instant>,
    /// The user has heard how to share the notifications.
    offered: bool,
    /// The phone's own word about its AssistiveTouch switch, asked when no pointer showed.
    switch: Option<bool>,
    /// The cable is in and the switch is off, so this PC can turn it on once the user says yes.
    can_turn_on: bool,
    /// The user has been asked for that and the next call brought no yes. No answer is a no: from then on only the way by
    /// hand is shown, and a yes of theirs still counts.
    declined: bool,
    /// The user was asked for real fingers. Once: no answer is a no.
    fingers: Asked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turned {
    On,
    /// By the user, so it isn't ours to turn off again.
    WasOn,
    /// It could not be written down whose it is, so nothing was changed.
    NotNoted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Asked {
    #[default]
    Never,
    /// A yes in the next call is for this.
    Now,
    Over,
}

impl Progress {
    /// The last pointer test found no trace of a pointer.
    pub(crate) fn off(&self) -> bool {
        self.no_pointer
    }
}

/// Where a phone stands.
pub(crate) struct Stand {
    pub info: PhoneInfo,
    pub step: Option<Step>,
    pub why: Option<Error>,
}

/// After Zoom was switched, before anything is clicked. 0.8 s of lost clicks were seen, once.
const ZOOM_REST: Duration = Duration::from_millis(1500);
/// The one question about real fingers.
const FINGERS: &str = "One question for the user: may this PC use two fingers on this iPhone, to pinch and turn maps and photos? For each such gesture it turns AssistiveTouch off and Zoom on over the cable, for some seconds, and puts both back right after. Once now, it goes to the Home Screen and pushes its page a little aside and back, to see that fingers land right. If Zoom opens its magnifier window, it closes it with Zoom's own double tap of three fingers. If yes, call `setup` with action `next` and `confirm: true`. Everything else works without it";

/// iOS before 17 ignores the kind of Bluetooth pointer that our taps go through, whatever its settings say. By reports of
/// others: no such phone was ever tried here. So this is only said after a pointer test that showed nothing.
pub(crate) fn too_old(ios: &str) -> bool {
    ios.split('.').next().and_then(|n| n.trim().parse::<u32>().ok()).is_some_and(|n| n < 17)
}

pub(crate) fn old_ios(ios: &str) -> String {
    format!("This iPhone has iOS {ios}, and its screen shows no pointer from this PC. Before iOS 17, iPhones ignore the kind of pointer that iphone-mcp taps with, so most likely no setting will help. Tapping and typing need iOS 17 or newer; the screen, files, apps and logs work without them. Tell the user, and don't ask them to change settings")
}

impl Stand {
    /// As the refusal of a tool that needs a ready phone.
    pub fn error(&self) -> Error {
        let code = match self.step {
            Some(Step::PlugIn) => Code::NoPhone,
            Some(Step::InUse) => Code::PhoneInUse,
            Some(Step::Trust) => Code::NotTrusted,
            Some(Step::Driver) => Code::AdminRequired,
            Some(Step::AppleMode) => Code::WrongUsbMode,
            Some(Step::Video) => Code::CaptureLost,
            Some(Step::Unlock) => Code::PhoneLocked,
            Some(Step::Radio(_)) => Code::BluetoothUnavailable,
            Some(Step::AssistiveTouch) if too_old(&self.info.ios) => return Error::new(Code::PhoneNotReady, old_ios(&self.info.ios)),
            Some(Step::AssistiveTouch) => Code::AssistivetouchOff,
            _ => Code::PhoneNotReady,
        };
        let e = self.why.clone().unwrap_or_else(|| Error::new(code, "This phone is not ready: call `setup` with action `next`"));
        match &self.info.next_step {
            Some(s) if e.user_action.is_none() => e.user(s.clone()),
            _ => e,
        }
    }
}

impl Core {
    /// The user may have turned sharing on since the last call: by itself the phone is asked again only every 15 s.
    fn shares_now(&self, ask: &Ask, u: &Unit) -> Tri {
        let Ok(i) = u.inbox() else { return Tri::Unknown };
        i.retry();
        let end = Instant::now() + Duration::from_secs(3);
        while i.state() == Tri::Off && Instant::now() < end && !(ask.cancelled)() {
            std::thread::sleep(Duration::from_millis(50));
        }
        i.state()
    }

    /// Looks, changes nothing, and asks the phone nothing.
    pub(crate) fn stand(&self, u: &Arc<Unit>, seen: &[Seen]) -> Stand {
        let here = seen.iter().find(|s| s.udid == u.udid);
        let facts = u.known_facts().unwrap_or_default();
        let link = self.host.link(&u.udid);
        let or = |a: Option<&String>, b: &str| a.filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| b.into());
        if let Some(h) = here.filter(|h| !h.name.is_empty()) {
            *lock(&u.called) = h.name.clone();
        }
        let called = Some(lock(&u.called).clone());
        let mut info = PhoneInfo {
            id: u.udid.clone(),
            name: or(called.as_ref(), if facts.name.is_empty() { "iPhone" } else { &facts.name }),
            model: or(here.map(|h| &h.model), &facts.model),
            ios: or(here.map(|h| &h.ios), &facts.ios),
            state: PhoneState::Unplugged,
            locked: facts.locked,
            notifications: Tri::Unknown,
            usb_mode: here.and_then(|h| h.mode),
            controlled_by: u.controlled_by(),
            next_step: None,
        };
        if link.as_ref().is_some_and(|l| l.verified) {
            info.notifications = u.inbox().map_or(Tri::Unknown, |i| i.state());
        }
        let mut why = None;
        let (state, step) = 'at: {
            let Some(here) = here else {
                let back = self.host.wireless().is_some_and(|w| w.running && w.locked);
                break 'at (PhoneState::Unplugged, Some(if back { Step::Mirror } else { Step::PlugIn }));
            };
            // a phone that is captured over the cable can't mirror, so the cable stays quiet meanwhile
            if !here.wireless && self.host.wireless().is_some_and(|w| w.running) {
                break 'at (PhoneState::Trusted, Some(Step::Mirror));
            }
            if let Some(p) = self.host.in_use() {
                why = Some(Error::new(Code::PhoneInUse, format!("{p} is using the phone")).user(format!("Close {p}")));
                break 'at (PhoneState::Plugged, Some(Step::InUse));
            }
            if here.cable && here.trusted == Some(false) {
                break 'at (PhoneState::Plugged, Some(Step::Trust));
            }
            // over Wi-Fi the picture needs no driver
            if !here.wireless && here.mode != Some(UsbMode::Control) {
                let st = if here.trusted == Some(true) { PhoneState::Trusted } else { PhoneState::Plugged };
                break 'at (st, Some(if u.keep_apple.load(Relaxed) { Step::AppleMode } else { Step::Driver }));
            }
            // stopped capture starts by itself when it's needed
            let video = u.eyes.state();
            if matches!(video, VideoState::Lost | VideoState::NoSignal | VideoState::Starting) {
                break 'at (PhoneState::DriverReady, Some(Step::Video));
            }
            let radio = self.host.radio();
            if radio != Radio::On {
                break 'at (PhoneState::Streaming, Some(Step::Radio(radio)));
            }
            let bonds = self.host.bonds();
            let mine = link.as_ref().and_then(|l| bonds.iter().find(|b| b.id == l.bond));
            let free = || bonds.iter().filter(|b| self.host.known().iter().all(|k| *k == u.udid || seen.iter().all(|s| s.udid != *k) || self.host.link(k).is_none_or(|l| l.bond != b.id)));
            let verified = mine.is_some() && link.as_ref().is_some_and(|l| l.verified);
            let listening = if verified { mine.is_some_and(|b| b.listening) } else { free().any(|b| b.listening) };
            if !verified && free().next().is_none() {
                break 'at (PhoneState::BtAdvertising, Some(Step::Pair));
            }
            if !listening {
                break 'at (PhoneState::BtBonded, Some(Step::Listen));
            }
            if !verified {
                let p = lock(&u.setup);
                let step = if p.locked { Step::Unlock } else if p.dialog { Step::Dialog } else if p.unclear { Step::Unclear } else if p.no_pointer { Step::AssistiveTouch } else { Step::PointerTest };
                break 'at (PhoneState::HidReady, Some(step));
            }
            (PhoneState::Ready, None)
        };
        info.state = state;
        info.next_step = step.map(|s| self.words(u, s, None));
        // also after a replug, when Windows chose Apple's driver by itself
        if info.usb_mode == Some(UsbMode::Apple) && self.host.on_phone_internet(Duration::ZERO) {
            let next = info.next_step.take().map(|n| format!(" {n}")).unwrap_or_default();
            info.next_step = Some(format!("{}.{next}", crate::services::ON_PHONE_INTERNET));
        }
        Stand { info, step, why }
    }

    /// The step in plain words. `hint`: where in Settings the user is now.
    fn words(&self, u: &Unit, s: Step, hint: Option<AssistiveTouchPage>) -> String {
        let pc = self.host.pc_name();
        let ios = self.host.scan().into_iter().find(|h| h.udid == u.udid).map(|h| h.ios).filter(|v| !v.is_empty());
        let ios = ios.or_else(|| u.known_facts().map(|f| f.ios)).unwrap_or_default();
        match s {
            Step::AssistiveTouch if too_old(&ios) => old_ios(&ios),
            Step::PlugIn | Step::Mirror => self.come_in_reach(),
            Step::InUse => "Another program on this PC is using the phone. Close it.".into(),
            Step::Trust => match self.host.trusting(&u.udid) {
                Trusting::Asked => "Unlock the iPhone, tap Trust once on the \"Trust This Computer?\" question and enter the passcode.",
                Trusting::Apple => "Unlock the iPhone. Apple's software on this PC puts the \"Trust This Computer?\" question on it: tap Trust once and enter the passcode. If no question shows, leave the iPhone connected and unlocked: this PC then asks by itself.",
                Trusting::Locked => "Unlock the iPhone. Then tap Trust once on the \"Trust This Computer?\" question and enter the passcode.",
                Trusting::Denied => "Don't Trust was tapped on the iPhone, so this PC doesn't ask again by itself. Ask the user. If they want to go on, call `setup` with action `next` and `confirm: true`, then have them tap Trust once on the question and enter the passcode.",
            }
            .into(),
            Step::Driver => { let again = if self.host.admin_declined() { "Windows asked before and permission was not given. " } else { "" }; format!("{again}This PC has to switch the phone's USB driver so that it can see the screen. Windows will ask for administrator permission once, and the switch installs a local signing certificate on this PC, which `iphone-mcp uninstall` removes again. From then on iTunes and Apple Devices can't see the phone, also when this program isn't running, until it is given back, which you can do when they are needed. Ask the user if that is all right, then call `setup` again with `confirm: true`.") }
            Step::AppleMode => "The phone is in `apple` USB mode, as asked. Switch back with `device`, action `usb_mode`, mode `control`, when iTunes or Apple Devices is no longer needed.".into(),
            Step::Video => "Unlock the iPhone and keep its screen on. If the picture still doesn't come, unplug the cable and plug it in again.".into(),
            Step::Unlock => "Unlock the iPhone and leave it on any screen.".into(),
            Step::Radio(Radio::Missing) => "This PC has no Bluetooth adapter. Input needs one: plug in a USB Bluetooth adapter.".into(),
            Step::Radio(Radio::NoPeripheral) => "This PC's Bluetooth adapter can't act as a keyboard. Plug in another USB Bluetooth adapter.".into(),
            Step::Radio(_) => "Turn on Bluetooth on this PC.".into(),
            Step::Pair => match self.host.pairing_code() {
                Some(code) => format!("On the iPhone, check that the code is {code} and tap Pair."),
                None => format!("On the iPhone, open Settings > Bluetooth, tap \"{pc}\" and then Pair."),
            },
            Step::Listen if lock(&u.setup).cleared => format!("On the iPhone, open Settings > Bluetooth, tap the (i) next to \"{pc}\", tap Forget This Device, then tap \"{pc}\" again and Pair."),
            Step::Listen => format!("On the iPhone, open Settings > Bluetooth and check that Bluetooth is on and \"{pc}\" is connected; tap it if it isn't."),
            Step::Dialog if lock(&u.asks).now() == Some(Question::Trust) => "The iPhone shows the question \"Trust This Computer?\", so nothing is sent to it. Tap Trust on the iPhone, and enter the passcode if it asks.".into(),
            Step::Dialog => "A question covers the iPhone's screen, so the pointer can't be tested. Answer or close it on the iPhone.".into(),
            Step::Unclear => "The pointer could not be made out on this screen. On the iPhone, go to the Home Screen or to a page of Settings, and leave it there.".into(),
            Step::PointerTest => "Nothing to do: the PC is testing the pointer. Leave the iPhone unlocked.".into(),
            Step::AssistiveTouch => match hint {
                Some(AssistiveTouchPage::AssistiveTouch) => "Turn on the AssistiveTouch switch at the top of this page.",
                Some(AssistiveTouchPage::Touch) => "Tap AssistiveTouch at the top of this page, then turn it on.",
                Some(AssistiveTouchPage::Accessibility) => "Tap Touch on this page, then AssistiveTouch, and turn it on.",
                Some(AssistiveTouchPage::Settings) => "Tap Accessibility on this page, then Touch, then AssistiveTouch, and turn it on.",
                None => {
                    let (switch, can, declined) = { let p = lock(&u.setup); (p.switch, p.can_turn_on, p.declined) };
                    return match switch {
                        _ if can && declined => "On the iPhone, open Settings > Accessibility > Touch > AssistiveTouch and turn it on. Don't ask again whether this PC should do it. Only if the user now wants that of their own accord: `confirm: true` still does it.",
                        _ if can => "AssistiveTouch is off on the iPhone, and iOS shows a PC's pointer only through it. This PC can turn on this one setting over the cable. It stays on until `setup` with action `forget`, and shows a round floating button, which Always Show Menu on the same page hides. Ask the user, and if that is all right, call `setup` again with `confirm: true`. Or they do it by hand: Settings > Accessibility > Touch > AssistiveTouch.",
                        Some(false) => "AssistiveTouch is off, and without the cable this PC can't turn it on. On the iPhone, open Settings > Accessibility > Touch > AssistiveTouch and turn it on.",
                        _ => "On the iPhone, open Settings > Accessibility > Touch > AssistiveTouch and turn it on.",
                    }
                    .into();
                }
            }
            .into(),
        }
    }

    /// How to connect a phone that isn't: by cable or, where that is offered, over Wi-Fi.
    fn come_in_reach(&self) -> String {
        match self.host.wireless() {
            Some(w) if w.running => w.step.unwrap_or_else(|| "The iPhone is connecting over Wi-Fi. Keep it unlocked.".into()) + " To use a cable instead, call `setup` with action `cable`.",
            Some(_) => format!("Let the user choose. With a cable, which is faster and gives access to files, apps and logs: {PLUG_IN} Without one, over the same Wi-Fi: call `setup` with action `wireless`."),
            None => PLUG_IN.into(),
        }
    }

    pub(crate) fn result(&self, u: Option<&Arc<Unit>>, s: Option<Stand>, notes: Vec<String>) -> SetupResult {
        let step = s.as_ref().map_or(Some(Step::PlugIn), |s| s.step);
        let text = match (u, step) {
            (Some(u), Some(Step::AssistiveTouch)) => Some(self.words(u, Step::AssistiveTouch, self.page(u))),
            (_, Some(Step::PlugIn | Step::Mirror)) => Some(self.come_in_reach()),
            (Some(u), Some(s)) => Some(self.words(u, s, None)),
            _ => None,
        };
        // only the user can have the question asked once more
        let no = step == Some(Step::Trust) && u.is_some_and(|u| self.host.trusting(&u.udid) == Trusting::Denied);
        SetupResult {
            ready: step.is_none(),
            step: text,
            watching: !no && !matches!(step, None | Some(Step::Driver | Step::AppleMode | Step::Radio(Radio::Missing | Radio::NoPeripheral))),
            needs_confirm: no || step == Some(Step::Driver) && !self.host.admin_ready() || step == Some(Step::AssistiveTouch) && u.is_some_and(|u| { let p = lock(&u.setup); p.can_turn_on && !p.declined }),
            phone: s.map(|s| s.info),
            notes,
        }
    }

    /// Which Settings page the user is on.
    fn page(&self, u: &Unit) -> Option<AssistiveTouchPage> {
        let f = u.eyes.latest()?;
        vision::assistive_touch_page(&u.read(&f).ok()?)
    }

    pub(crate) fn setup(self: &Arc<Self>, ask: &Ask, a: SetupArgs) -> Result<SetupResult> {
        let unit = || match self.choose(ask.client.id, a.phone.as_deref()) {
            Err(e) if e.code == Code::NoPhone && a.phone.is_none() => Ok(None),
            r => r.map(Some),
        };
        match a.action {
            SetupAction::Wireless => self.go_wireless(ask, a.phone.as_deref(), a.confirm),
            SetupAction::Cable => self.go_cable(ask, a.phone.as_deref()),
            SetupAction::Next => {
                let r = self.next(ask, a.phone.as_deref(), a.confirm);
                // the user does what it says, on the phone
                lock(&self.units).values().for_each(|u| u.byhand.forget());
                r
            }
            SetupAction::Status => {
                let u = unit()?;
                let s = u.as_ref().map(|u| self.stand(u, &self.host.scan()));
                Ok(self.result(u.as_ref(), s, Vec::new()))
            }
            SetupAction::Select => {
                let named = a.phone.as_deref().ok_or_else(|| Error::new(Code::BadRequest, "`select` needs `phone`"))?;
                let u = self.choose(ask.client.id, Some(named))?;
                self.memory(ask.client.id, |m| m.selected = Some(u.udid.clone()));
                let s = self.stand(&u, &self.host.scan());
                Ok(self.result(Some(&u), Some(s), vec!["This phone is used from now on".into()]))
            }
            SetupAction::Repair => {
                let u = self.choose(ask.client.id, a.phone.as_deref())?;
                self.repair(ask, &u, a.confirm)
            }
            SetupAction::Forget => {
                let u = self.choose(ask.client.id, a.phone.as_deref())?;
                if !a.confirm {
                    return Err(Error::new(Code::NotPermitted, "This removes the phone's pairing from this PC: ask the user, then call again with `confirm: true`"));
                }
                let _lease = u.take(ask.client, false, &self.trace)?;
                u.let_go();
                let given_back = self.give_back(&u);
                let left = self.host.forget(&u.udid)?;
                self.host.set_link(&u.udid, None);
                *lock(&u.setup) = Progress::default();
                let s = self.stand(&u, &self.host.scan());
                let mut r = self.result(Some(&u), Some(s), [vec!["This PC forgot the phone".into()], given_back, left_records(&left)].concat());
                r.step = Some(format!("To finish, on the iPhone open Settings > Bluetooth, tap the (i) next to \"{}\" and tap Forget This Device.", self.host.pc_name()));
                Ok(r)
            }
        }
    }

    pub(crate) fn next(self: &Arc<Self>, ask: &Ask, named: Option<&str>, mut confirm: bool) -> Result<SetupResult> {
        let end = Instant::now() + self.cfg.setup_wait;
        let mut notes = Vec::new();
        let u = loop {
            match self.choose(ask.client.id, named) {
                Ok(u) => break u,
                Err(e) if e.code == Code::NoPhone && named.is_none() => {}
                Err(e) => return Err(e),
            }
            // a step the user doesn't know yet is something to tell, not something to wait for
            let step = Some(self.come_in_reach());
            let told = self.memory(ask.client.id, |m| std::mem::replace(&mut m.told, step.clone()));
            if told != step || Instant::now() >= end || (ask.cancelled)() {
                return Ok(self.result(None, None, notes));
            }
            self.host.changed(Duration::from_millis(500).min(end.saturating_duration_since(Instant::now())));
        };
        self.memory(ask.client.id, |m| m.told = None);
        let told = {
            let mut p = lock(&u.setup);
            p.declined |= !confirm && p.can_turn_on && p.told == Some(Step::AssistiveTouch);
            p.told
        };
        let mut said = None;
        loop {
            if self.paused.load(Relaxed) {
                return Err(paused());
            }
            let seen = self.host.scan();
            let s = self.stand(&u, &seen);
            let done = |c: &Core, s: Stand, notes| {
                lock(&u.setup).told = s.step;
                Ok(c.result(Some(&u), Some(s), notes))
            };
            // a picture that comes back meanwhile doesn't end a pairing that runs
            if !matches!(s.step, Some(Step::Pair | Step::Listen | Step::Video)) {
                self.host.advertise(None)?;
            }
            let Some(step) = s.step else {
                let lang = u.facts(Duration::from_secs(300)).ok().and_then(|f| f.language).filter(|l| !self.host.reads(l));
                notes.extend(lang.map(|l| format!("The phone is set to '{l}', and Windows has no text recognition for it. Labels may not be found: use positions, or add that language in the PC's Settings > Time & language")));
                let asks = self.offer_fingers(ask, &u, &mut confirm, &mut notes)?;
                self.adopt(&u, &mut confirm, &mut notes)?;
                let mut s = s;
                if s.info.notifications == Tri::Off && std::mem::replace(&mut lock(&u.setup).offered, true) {
                    s.info.notifications = self.shares_now(ask, &u);
                }
                if s.info.notifications == Tri::Off {
                    notes.push(format!("Optional, offer it once: with Settings > Bluetooth > (i) next to \"{}\" > Share System Notifications on, you can also read the phone's notifications. Everything else works without it.", self.host.pc_name()));
                }
                // an AI app that starts nothing any more can't say so itself
                static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if self.cfg.entries && !TOLD.swap(true, Relaxed) {
                    for e in crate::entries::old() {
                        notes.push(format!("Tell the user once: the entry \"{}\" in {} still starts the version from before this program's new name, which is gone. This is what they have to change, for them to copy: {}", e.name, e.app, e.change));
                    }
                }
                // at the first connection: which of this phone's apps are blocked, for the user to correct
                if self.cfg.blocked.in_force() && self.cfg.blocked.found().is_none() && u.apps().is_ok() {
                    notes.push("Tell the user once: some apps (Settings, Wallet, banks, password apps and the like) are blocked for you. `iphone-mcp apps blocked` in a terminal shows which on their phone and why, and they can change it".into());
                }
                let r = done(self, s, notes)?;
                return Ok(SetupResult { needs_confirm: r.needs_confirm || asks, ..r });
            };
            // the PC's own part of the step; the steps that follow it may then need nobody either
            let over = Instant::now() >= end || (ask.cancelled)();
            let moved = !over && self.advance(ask, &u, step, &mut confirm, &mut notes)?;
            if moved {
                if step == Step::PointerTest && self.host.scan().iter().all(|s| s.udid != u.udid) {
                    // it turned out to be a phone that was known by another id
                    let mut r = self.next(ask, None, false)?;
                    notes.append(&mut r.notes);
                    return Ok(SetupResult { notes, ..r });
                }
                continue;
            }
            let own = matches!(step, Step::PointerTest);
            // the PIN of a phone that wants to mirror is news too
            let news = step == Step::Mirror && s.info.next_step != *said.get_or_insert_with(|| s.info.next_step.clone());
            let news = news || step == Step::Trust && self.host.trusting(&u.udid) == Trusting::Denied;
            if over || news || !own && told != Some(step) {
                let s = self.stand(&u, &self.host.scan());
                return done(self, s, notes);
            }
            self.host.changed(Duration::from_millis(300).min(end.saturating_duration_since(Instant::now())));
        }
    }

    /// Looks for the code of a pairing on this phone's screen. Not once the user took the phone back.
    fn shows(self: &Arc<Self>, u: &Arc<Unit>) -> Shows {
        let (core, unit) = (Arc::downgrade(self), Arc::downgrade(u));
        Arc::new(move |code| {
            let (Some(c), Some(u)) = (core.upgrade(), unit.upgrade()) else { return false };
            if c.paused.load(Relaxed) || u.wake().is_err() {
                return false;
            }
            u.eyes.latest().and_then(|f| u.read(&f).ok()).is_some_and(|lines| lines.iter().any(|l| has_code(&l.text, code)))
        })
    }

    /// A phone that an earlier run left on our driver works, but only the admin helper can return it.
    fn adopt(&self, u: &Unit, confirm: &mut bool, notes: &mut Vec<String>) -> Result<()> {
        if !self.host.left_over(&u.udid) {
            return Ok(());
        }
        if std::mem::take(confirm) {
            self.host.agree();
        } else if !self.host.admin_ready() {
            notes.push(LEFT_OVER.into());
            return Ok(());
        }
        self.host.adopt(&u.udid)
    }

    /// Does what the PC can for this step. True when it got somewhere.
    fn advance(self: &Arc<Self>, ask: &Ask, u: &Arc<Unit>, step: Step, confirm: &mut bool, notes: &mut Vec<String>) -> Result<bool> {
        match step {
            Step::Trust => {
                if self.host.trusting(&u.udid) == Trusting::Denied && std::mem::take(confirm) {
                    self.host.ask_trust_again(&u.udid);
                }
                Ok(self.host.trust(&u.udid).is_ok())
            }
            Step::Driver => {
                if std::mem::take(confirm) {
                    self.host.agree();
                } else if !self.host.admin_ready() {
                    return Ok(false);
                }
                (ask.progress)(0.0, 1.0, "Switching the USB driver".into());
                self.switch_mode(u, UsbMode::Control, false)?;
                notes.push("The phone's USB driver was switched".into());
                Ok(true)
            }
            Step::Video => {
                let _ = u.wake();
                Ok(false)
            }
            Step::Pair | Step::Listen => {
                self.host.advertise(Some(self.shows(u)))?;
                // the code is looked for in the picture, and starting it takes a while
                let _ = u.picture(ask.cancelled);
                Ok(false)
            }
            Step::PointerTest | Step::AssistiveTouch | Step::Unlock | Step::Dialog | Step::Unclear => {
                let _lease = u.take(ask.client, false, &self.trace)?;
                // a yes counts only for what the user was told
                if step == Step::AssistiveTouch && lock(&u.setup).can_turn_on && std::mem::take(confirm) {
                    return self.turn_on_assistive(ask, u, notes);
                }
                let r = self.pointer_test(u, ask.cancelled);
                if matches!(r, Ok(None)) {
                    self.ask_switch(u);
                }
                match r {
                    Ok(Some(_)) => {
                        // the user has just turned it on by hand
                        if step == Step::AssistiveTouch {
                            std::thread::sleep(self.cfg.pace.switched);
                        }
                        notes.push("The pointer works, and it moves on this phone".into());
                        Ok(true)
                    }
                    // the first time this changes the step to turning AssistiveTouch on
                    Ok(None) => Ok(matches!(step, Step::PointerTest | Step::Unlock)),
                    Err(e) if matches!(e.code, Code::PhoneLocked | Code::LockUnknown) => Ok(step != Step::Unlock),
                    Err(e) => Err(e),
                }
            }
            _ => Ok(false),
        }
    }

    /// No pointer showed: what the phone says about its switch, and whether this PC could turn it on.
    fn ask_switch(&self, u: &Unit) {
        let cable = self.host.scan().iter().any(|s| s.udid == u.udid && s.cable);
        let none = lock(&u.setup).no_pointer;
        let says = if none { u.usb().and_then(|d| d.switch(Switch::AssistiveTouch)).ok().flatten() } else { None };
        let mut p = lock(&u.setup);
        (p.switch, p.can_turn_on) = (says, says == Some(false) && cable);
    }

    /// The user said yes to this one setting. True when the pointer then showed.
    fn turn_on_assistive(&self, ask: &Ask, u: &Arc<Unit>, notes: &mut Vec<String>) -> Result<bool> {
        lock(&u.setup).can_turn_on = false;
        match self.turn_on(u) {
            Ok(Turned::NotNoted) => {
                notes.push("This PC could not write down that AssistiveTouch was off before, so it did not turn it on: it has to be done by hand".into());
                return Ok(false);
            }
            Ok(Turned::On) => notes.push("AssistiveTouch was turned on over the cable. `setup` with action `forget` turns it off again".into()),
            Ok(Turned::WasOn) => {}
            // the user's own word, not the phone's. Their yes stands for when they go on
            Err(e) if matches!(e.code, Code::ControlPaused | Code::Cancelled) => {
                lock(&u.setup).can_turn_on = true;
                return Err(e);
            }
            Err(e) => {
                tracing::warn!("AssistiveTouch was not turned on: {}", e.detail);
                notes.push("The iPhone did not let this PC turn on AssistiveTouch, so it has to be done by hand".into());
                return Ok(false);
            }
        }
        // iOS takes a moment to show it
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            match self.pointer_test(u, ask.cancelled) {
                Ok(Some(_)) => {
                    std::thread::sleep(self.cfg.pace.switched);
                    notes.push("The pointer works, and it moves on this phone".into());
                    return Ok(true);
                }
                Ok(None) if Instant::now() < end && !(ask.cancelled)() => self.host.changed(Duration::from_millis(300)),
                Ok(None) => {
                    self.ask_switch(u);
                    return Ok(false);
                }
                Err(e) if matches!(e.code, Code::PhoneLocked | Code::LockUnknown) => return Ok(true),
                Err(e) => return Err(e),
            }
        }
    }

    /// Turns on AssistiveTouch if it is off, and remembers that it was us.
    fn turn_on(&self, u: &Unit) -> Result<Turned> {
        let d = u.usb()?;
        if d.switch(Switch::AssistiveTouch)? != Some(false) {
            return Ok(Turned::WasOn);
        }
        self.may_change()?;
        // on the disk first: a program that ends here must still know whose it is
        let note = |ours| self.host.keep(&u.udid, Kept { assistive: ours, ..self.host.kept(&u.udid) });
        if !note(true) {
            return Ok(Turned::NotNoted);
        }
        let r = d.set_switch(Switch::AssistiveTouch, true);
        if r.is_err() && d.switch(Switch::AssistiveTouch).is_ok_and(|now| now != Some(true)) {
            note(false);
        }
        r.map(|()| Turned::On)
    }

    /// Puts back what this PC changed, for a phone that is being forgotten.
    fn give_back(&self, u: &Unit) -> Vec<String> {
        let mut k = self.host.kept(&u.udid);
        let d = self.may_change().and_then(|()| u.usb()).ok();
        let said = switches::give_back(&mut k, d);
        self.host.keep(&u.udid, k);
        said
    }

    /// For a phone that is ready otherwise and on the cable: whether two fingers may be used, one question, once. After the yes
    /// it is tried out. True while an answer is awaited.
    fn offer_fingers(&self, ask: &Ask, u: &Arc<Unit>, confirm: &mut bool, notes: &mut Vec<String>) -> Result<bool> {
        let k = self.host.kept(&u.udid);
        if !self.cfg.touch || k.fingers && k.straight || !self.host.scan().iter().any(|s| s.udid == u.udid && s.cable) {
            return Ok(false);
        }
        if !k.fingers {
            match std::mem::replace(&mut lock(&u.setup).fingers, Asked::Over) {
                Asked::Over => return Ok(false),
                Asked::Never => {
                    let d = u.usb()?;
                    if d.switch(Switch::AssistiveTouch).ok().flatten().is_none() || d.switch(Switch::Zoom).ok().flatten().is_none() {
                        return Ok(false);
                    }
                    notes.push(FINGERS.into());
                    lock(&u.setup).fingers = Asked::Now;
                    return Ok(true);
                }
                Asked::Now if !std::mem::take(confirm) => return Ok(false),
                Asked::Now => {}
            }
            if !self.host.keep(&u.udid, Kept { fingers: true, ..k }) {
                notes.push("This PC could not write down the user's yes, so two fingers stay off. Everything else works".into());
                return Ok(false);
            }
        }
        match self.try_fingers(ask, u) {
            Ok(()) => {
                let k = self.host.kept(&u.udid);
                self.host.keep(&u.udid, Kept { straight: true, ..k });
                u.touching.proven.store(true, Relaxed);
                notes.push("Two fingers work: they landed right on the Home Screen, and the iPhone's settings are as before. `pinch` uses them".into());
            }
            // the user's yes holds, and the next call tries again
            Err(e) if matches!(e.code, Code::ControlPaused | Code::Cancelled) => return Err(e),
            Err(e) => notes.push(format!("Two fingers don't work yet, everything else does: {}. The next `setup` tries again", e.detail)),
        }
        Ok(false)
    }

    /// On the Home Screen, whose page is pushed aside a little and brought back.
    fn try_fingers(&self, ask: &Ask, u: &Arc<Unit>) -> Result<()> {
        self.may_change()?;
        let _lease = u.take(ask.client, false, &self.trace)?;
        let _turn = u.my_turn(ask.cancelled)?;
        let locked = u.says_locked(Duration::from_secs(1)).unwrap_or(true);
        if locked {
            return Err(crate::unit::locked());
        }
        if u.eyes.recording().is_some() || lock(&self.units).values().any(|o| o.udid != u.udid && o.in_call()) {
            return Err(Error::new(Code::PhoneBusy, "A recording runs, or another iPhone is being used through this PC, and trying them out would break in on that"));
        }
        self.heed_question(u, true, ask.cancelled)?;
        let check = || {
            self.may_change()?;
            if (ask.cancelled)() { Err(Error::new(Code::Cancelled, "Cancelled")) } else { Ok(()) }
        };
        let h = u.hands()?;
        h.home()?;
        u.note_input();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            check()?;
            std::thread::sleep(Duration::from_millis(500));
            let f = u.picture(ask.cancelled)?;
            let p = f.planes();
            if u.home_shows(&f)? == Some(true) || !crate::exec::grid_of(&*u.read(&f)?, (p.width as f32, p.height as f32)).is_empty() {
                break;
            }
            if Instant::now() > end {
                return Err(Error::new(Code::NotConfirmed, "The iPhone's Home Screen was not seen to come up, and only there it can be tried out"));
            }
        }
        // what may be shown of the screen from here on has to be proven anew
        *lock(&u.app) = None;
        u.touch_on()?;
        let _open = u.pass.open(crate::pass::Kind::Rest);
        let r = u.listens(true, &*h, self.cfg.pace.reconnect, &check).and_then(|()| {
            std::thread::sleep(crate::touch::FIRST);
            crate::touch::straight(u, &*h, &check)
        });
        let back = u.touch_off();
        u.note_input();
        r?;
        back?;
        u.listens(false, &*h, self.cfg.pace.reconnect, &check)?;
        std::thread::sleep(ZOOM_REST);
        // wakes the pointer, whose first click would be lost otherwise
        h.park()?;
        std::thread::sleep(self.cfg.pace.switched);
        Ok(())
    }

    /// Moves the pointer in a small pattern and watches this phone's picture. Seen moving: AssistiveTouch is on, input
    /// works, and this bond is this phone's. No tap is ever sent here. None: nothing moved for any bond.
    pub(crate) fn pointer_test(&self, u: &Arc<Unit>, cancelled: &dyn Fn() -> bool) -> Result<Option<String>> {
        let _turn = u.my_turn(cancelled)?;
        let first = u.picture(cancelled)?;
        let looks = u.eyes.state() == VideoState::Black || vision::is_lock_screen(&u.read(&first)?, first.planes().height);
        let locked = u.says_locked(Duration::from_secs(1)).unwrap_or(looks);
        lock(&u.setup).locked = locked;
        if locked {
            return Err(crate::unit::locked());
        }
        if self.heed_question(u, true, cancelled).is_err() {
            let mut p = lock(&u.setup);
            (p.no_pointer, p.unclear, p.dialog) = (false, false, true);
            return Ok(None);
        }
        // a renewed connection has other pictures
        let first = u.picture(cancelled)?;
        // the bond of a phone that isn't in reach may be this one's, seen another way
        let seen = self.host.scan();
        let others: Vec<_> = self.host.known().into_iter().filter(|k| *k != u.udid && seen.iter().any(|s| s.udid == *k)).filter_map(|k| self.host.link(&k)).filter(|l| l.verified).map(|l| l.bond).collect();
        let mut unclear = false;
        for b in self.host.bonds().into_iter().filter(|b| b.listening && !others.contains(&b.id)) {
            let Some(hands) = self.host.hands(&b.id).map(|h| u.careful(h)) else { continue };
            let sight = pointer_moves(u, &*hands, &first)?;
            unclear |= sight == Sight::Unclear;
            if sight == Sight::Moves {
                let _ = hands.park();
                let before = self.host.known().into_iter().find(|k| *k != u.udid && self.host.link(k).is_some_and(|l| l.bond == b.id));
                match before.filter(|_| seen.iter().any(|s| s.udid == u.udid && !s.cable)) {
                    // the same bond on a screen that came over Wi-Fi: no new phone
                    Some(known) => {
                        self.host.set_link(&known, Some(Link { bond: b.id.clone(), verified: true }));
                        self.host.same_phone(&u.udid, &known);
                        // for the clients it stays the phone they used
                        for m in lock(&self.clients).values_mut() {
                            for id in [&mut m.last, &mut m.selected] {
                                if id.as_deref() == Some(&u.udid) {
                                    *id = Some(known.clone());
                                }
                            }
                        }
                        return Ok(Some(b.id));
                    }
                    None => self.host.set_link(&u.udid, Some(Link { bond: b.id.clone(), verified: true })),
                }
                let before = {
                    let mut p = lock(&u.setup);
                    (p.no_pointer, p.unclear, p.dialog) = (false, false, false);
                    (p.switch, p.can_turn_on) = (None, false);
                    p.before.take()
                };
                if let Some(before) = before {
                    learn_button(u, &before);
                }
                return Ok(Some(b.id));
            }
        }
        let dialog = u.eyes.latest().is_some_and(|f| u.read(&f).is_ok()) && lock(&u.asks).now().is_some();
        let mut p = lock(&u.setup);
        // AssistiveTouch is off only when no trace of a pointer showed anywhere
        (p.no_pointer, p.unclear, p.dialog) = (!unclear && !dialog, unclear, dialog);
        p.before = u.eyes.latest();
        Ok(None)
    }

    /// PRD 7.5, one stage per call; stops as soon as the phone listens again.
    fn repair(self: &Arc<Self>, ask: &Ask, u: &Arc<Unit>, confirm: bool) -> Result<SetupResult> {
        let seen = self.host.scan();
        let s = self.stand(u, &seen);
        let Some(link) = self.host.link(&u.udid) else {
            return Ok(self.result(Some(u), Some(s), vec!["This phone has no pairing to repair: continue with `next`".into()]));
        };
        let _lease = u.take(ask.client, false, &self.trace)?;
        let listens = |most: Duration| {
            let end = Instant::now() + most;
            loop {
                if self.host.bonds().iter().any(|b| b.id == link.bond && b.listening) {
                    return true;
                }
                if Instant::now() >= end || (ask.cancelled)() {
                    return false;
                }
                self.host.changed(Duration::from_millis(250));
            }
        };
        let fixed = |note: &str| {
            *lock(&u.setup) = Progress::default();
            Ok(self.result(Some(u), Some(self.stand(u, &self.host.scan())), vec![note.into()]))
        };
        let offer = |stage: u8, step: String, note: &str| {
            lock(&u.setup).repair = stage;
            let info = self.stand(u, &self.host.scan()).info;
            Ok(SetupResult { phone: Some(info), ready: false, step: Some(step), watching: false, needs_confirm: true, notes: vec![note.into()] })
        };
        let pc = self.host.pc_name();
        let radio_words = "Repairing needs Bluetooth on this PC to be turned off and on. This disconnects the user's other Bluetooth devices for a moment, such as a mouse or headphones. Ask first, then call `setup` with action `repair` and `confirm: true`. Without `confirm` this step is skipped.";
        let clear_words = format!("The pairing itself seems broken. This PC can clear its record of this one phone; the user then has to forget \"{pc}\" on the iPhone and pair again. Ask first, then call `setup` with action `repair` and `confirm: true`.");
        let stage = lock(&u.setup).repair;
        if stage == 0 {
            (ask.progress)(0.0, 3.0, "Restarting the Bluetooth connection".into());
            self.host.restart_advertising()?;
            if listens(RECONNECT) {
                return fixed("Restarting the connection was enough: the phone listens again");
            }
            return offer(1, radio_words.into(), "Restarting the connection did not help");
        }
        if stage == 1 && confirm {
            (ask.progress)(1.0, 3.0, "Restarting the Bluetooth radio".into());
            self.host.restart_radio()?;
            if listens(RECONNECT * 2) {
                return fixed("Restarting Bluetooth was enough: the phone listens again");
            }
            return offer(2, clear_words, "Restarting Bluetooth did not help");
        }
        if stage == 1 || !confirm {
            return offer(2, clear_words, "The Bluetooth restart was skipped");
        }
        if lock(&u.setup).cleared {
            let why = self.host.stale(&link.bond).unwrap_or_else(|| "the phone does not connect to this PC's keyboard".into());
            return Err(Error::new(Code::BondStale, format!("The pairing was already renewed once and still fails: {why}")).user(format!("On the iPhone, forget \"{pc}\" in Settings > Bluetooth, restart the iPhone, then pair again")));
        }
        // a prompt on the phone may still be answered: clearing under it makes a second one
        let since = *lock(&u.setup).waiting_since.get_or_insert_with(Instant::now);
        if self.host.pairing_code().is_some() && since.elapsed() < PROMPT {
            return offer(2, format!("The iPhone may still show a pairing question for \"{pc}\". Ask the user to answer it, and repair again if it doesn't help."), "Waiting for the phone's own pairing question");
        }
        (ask.progress)(2.0, 3.0, "Clearing this phone's pairing".into());
        let left = self.host.forget(&u.udid)?;
        self.host.set_link(&u.udid, None);
        *lock(&u.setup) = Progress { cleared: true, told: Some(Step::Pair), ..Progress::default() };
        self.host.advertise(Some(self.shows(u)))?;
        let mut r = self.result(Some(u), Some(self.stand(u, &self.host.scan())), [vec!["This PC's record of the phone was cleared".into()], left_records(&left)].concat());
        r.step = Some(format!("On the iPhone, open Settings > Bluetooth, tap the (i) next to \"{pc}\" and tap Forget This Device. Then tap \"{pc}\" in the list and Pair. Call `setup` with action `next` while the user does it."));
        r.watching = true;
        Ok(r)
    }
}

/// The line shows this code, in any script's digits and grouped or not. One letter may be misread: a stranger's code
/// comes that close once in some 18,000 pairings, and then only while the phone shows one, too.
fn has_code(line: &str, code: &str) -> bool {
    let gap = |c: &char| c.is_whitespace() || *c == '-' || matches!(*c, '\u{200e}' | '\u{200f}' | '\u{2066}'..='\u{2069}');
    let t: Vec<char> = line.chars().filter(|c| !gap(c)).map(|c| c.to_digit(10).or_else(|| other_digit(c)).and_then(|d| char::from_digit(d, 10)).unwrap_or(c)).collect();
    let code: Vec<char> = code.chars().filter(|c| !gap(c)).collect();
    code.len() >= 4 && t.windows(code.len()).any(|w| w.iter().zip(&code).filter(|(a, b)| a != b).count() <= 1)
}

/// Arabic, Persian and Devanagari digits.
fn other_digit(c: char) -> Option<u32> {
    [0x0660, 0x06F0, 0x0966].iter().find_map(|z| (c as u32).checked_sub(*z).filter(|d| *d < 10))
}

fn left_records(names: &[String]) -> Vec<String> {
    names.iter().map(|n| format!("Windows also has a Bluetooth pairing called \"{n}\", which may be this phone's or another one's, so it was not removed. If the user says it is this phone, they can remove it in the PC's Settings > Bluetooth & devices")).collect()
}

/// What moving the pointer showed.
#[derive(Clone, Copy, PartialEq)]
enum Sight {
    Moves,
    /// Something answered, but not clearly enough to say whose phone this is.
    Unclear,
    Nothing,
}

/// Where the pointer goes, in this order: across the picture and off the rows of most screens. The first only wakes it.
const PLACES: [(f64, f64); 7] = [(0.35, 0.4), (0.62, 0.58), (0.12, 0.72), (0.9, 0.3), (0.3, 0.16), (0.75, 0.84), (0.08, 0.5)];

/// Sends the pointer around and looks where it arrives. The disc seen at two places is proof. Over a button it melts
/// into the button's own highlight, so a small change right under it counts beside one clear sight of the disc.
fn pointer_moves(u: &Unit, hands: &dyn Hands, first: &Frame) -> Result<Sight> {
    let p = first.planes();
    let (w, h) = (p.width as f32, p.height as f32);
    let pt = vision::point_scale(p.width, p.height);
    u.host.fit(&u.udid, p.width, p.height);
    hands.set_rotation(u.turns(first));
    let go = |at: (f64, f64)| -> Result<Option<Frame>> {
        hands.point(at)?;
        // until the picture rests, 700 ms at most: other things may move too. Then the picture of that moment, for which
        // a slow PC may need longer
        let end = Instant::now() + Duration::from_millis(700);
        let mut last = u.eyes.latest().map(|f| f.id());
        while Instant::now() < end {
            match last.and_then(|l| u.eyes.newer(l, Duration::from_millis(80))) {
                Some(f) => last = Some(f.id()),
                None => break,
            }
        }
        u.picture(&|| false).map(Some)
    };
    let Some(mut before) = go(PLACES[0])? else { return Ok(Sight::Nothing) };
    let (mut discs, mut glows, mut anything) = (0, 0, false);
    for at in &PLACES[1..] {
        let Some(now) = go(*at)? else { break };
        if now.id() != before.id() {
            let to = (at.0 as f32 * w, at.1 as f32 * h);
            let (a, b) = (before.planes(), now.planes());
            if vision::find_pointer(&a, &b, Some((to, 40.0 * pt))).is_some() {
                discs += 1;
            } else {
                let v = vision::changed_boxes(Thumb::of(&*before), Thumb::of(&*now));
                // a list that scrolls or a video changes much more
                glows += (v.len() <= 4 && v.iter().any(|r| r.contains(to) && r.h <= 100.0 * pt)) as u32;
                anything |= vision::find_pointer(&a, &b, None).is_some();
            }
        }
        if discs >= 2 || discs >= 1 && glows >= 2 {
            return Ok(Sight::Moves);
        }
        before = now;
    }
    Ok(if discs + glows > 0 || anything { Sight::Unclear } else { Sight::Nothing })
}

/// AssistiveTouch was just turned on: its floating button is what is new on the screen.
fn learn_button(u: &Unit, before: &Frame) {
    let Some(now) = u.eyes.latest() else { return };
    if Thumb::of(&**before).width != Thumb::of(&*now).width {
        return;
    }
    if let Some(r) = vision::find_assistive_button(&before.planes(), &now.planes())
        && let Some(t) = Template::cut(&now.planes(), r) {
            u.saw_button(r, t, (now.planes().width, now.planes().height));
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_found_as_the_phone_writes_it() {
        for line in ["Confirm that code \u{201c}123456\u{201d} is shown on DESK", "123456", "123 456", "\u{200f}\u{0661}\u{0662}\u{0663}\u{0664}\u{0665}\u{0666}", "Code 12345G", "iPhone 14 123456"] {
            assert!(has_code(line, "123456"), "{line}");
        }
        for line in ["", "Confirm that code 654321 is shown", "12345", "9:41", "1234", "12GG56"] {
            assert!(!has_code(line, "123456"), "{line}");
        }
        assert!(!has_code("anything", "") && !has_code("1", "1"));
    }
}
