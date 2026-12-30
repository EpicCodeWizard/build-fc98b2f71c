//! What the observer needs from the PC: who is plugged in, drivers, the radio, bonds. `real` implements it with
//! Windows, the tests with simulated phones.

use std::sync::Arc;
use std::time::Duration;

use phone::{Device, Eyes, Hands, Messages};
use proto::{Code, Error, Result, UsbMode};
use serde::{Deserialize, Serialize};

use crate::ending::Step;

/// A phone in reach: on the cable, over the same Wi-Fi, or both. Each gives something else: the cable the device
/// services, either one the picture. Input always needs Bluetooth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub udid: String,
    pub name: String,
    pub model: String,
    pub ios: String,
    pub cable: bool,
    /// Its picture arrives over Wi-Fi.
    pub wireless: bool,
    /// Its device services answer over Wi-Fi.
    pub services: bool,
    /// The USB driver. None without a cable, and while it is changing.
    pub mode: Option<UsbMode>,
    /// None: not known yet.
    pub trusted: Option<bool>,
}

/// A phone paired over Bluetooth.
#[derive(Clone, Debug, PartialEq)]
pub struct Bond {
    /// Stays the same for as long as the pairing lives.
    pub id: String,
    pub name: String,
    /// It listens to the keyboard and pointer now.
    pub listening: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Radio {
    On,
    Off,
    Missing,
    /// Can't act as a keyboard: no LE peripheral role.
    NoPeripheral,
}

/// Where the phone's "Trust This Computer?" question stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trusting {
    /// This PC asks, or is about to.
    #[default]
    Asked,
    /// Apple's software serves the phone and asks by itself.
    Apple,
    /// The question comes when the phone is unlocked.
    Locked,
    /// Don't Trust was tapped.
    Denied,
}

/// Mirroring over Wi-Fi, for users who don't want a cable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wireless {
    /// This PC shows up under Screen Mirroring now.
    pub running: bool,
    /// `start_wireless` shows no Windows prompt.
    pub allowed: bool,
    /// What the user has to do next on the iPhone.
    pub step: Option<String>,
    /// What this PC is called under Screen Mirroring.
    pub name: String,
    /// Mirroring ended because the phone locked, not because the user stopped it.
    pub locked: bool,
}

/// Where things are on one phone's screen, as fractions of the picture. Positions only, no pictures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// AssistiveTouch's floating button, and the size of the picture it was seen in.
    pub button: Option<([f32; 4], (u32, u32))>,
    /// Spotlight or the app switcher may have been open when the program ended.
    pub private: bool,
    /// AssistiveTouch was off, and this PC turned it on.
    pub assistive: bool,
    /// The user agreed to real fingers.
    pub fingers: bool,
    /// Zoom's window was seen to be closed, so they land where they should.
    pub straight: bool,
    /// The user's switches while a gesture has changed them.
    pub lent: Option<crate::touch::Lent>,
}

/// How much CPU to spend on being quick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    Cold,
    Warm,
    Hot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub bond: String,
    /// The pointer was seen moving on this phone's screen. Never tap while this is false.
    pub verified: bool,
}

/// Whether one phone shows this code on its screen now.
pub type Shows = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Why our USB driver would be of no use on this PC.
#[derive(Clone, Debug)]
pub struct Missing {
    pub what: String,
    /// For the user.
    pub step: &'static str,
}

pub trait Host: Send + Sync {
    /// Phones in reach now. Cheap: called every second or so.
    fn scan(&self) -> Vec<Seen>;
    /// Its device services answer over Wi-Fi, also after a lock ended mirroring.
    fn by_wifi(&self, _udid: &str) -> bool {
        false
    }
    /// Waits until everything was looked at once since the start, at most this long.
    fn first_look(&self, _most: Duration) {}
    /// A phone left USB just now. When capture starts or stops it does, and is back in a second or two.
    fn coming_back(&self) -> bool {
        false
    }
    /// Returns when something may have changed, or after `most`.
    fn changed(&self, most: Duration);
    /// The program that holds the phones, when it isn't us.
    fn in_use(&self) -> Option<String>;
    /// Asks the phone to trust this PC, or checks on an earlier ask. Ok once trusted. `not_trusted` or
    /// `phone_locked` while the user has something to do.
    fn trust(&self, udid: &str) -> Result<()>;
    /// What the last `trust` found.
    fn trusting(&self, _udid: &str) -> Trusting {
        Trusting::Asked
    }
    /// Whether the phone takes a pair record we have, asked now. Puts nothing on its screen.
    fn trusts_us(&self, udid: &str) -> Result<bool> {
        Ok(self.scan().iter().any(|s| s.udid == udid && s.trusted == Some(true)))
    }
    /// After a no, `trust` puts no question on the phone until the user wants one more: this is that.
    fn ask_trust_again(&self, _udid: &str) {}
    /// This PC's internet connection goes through an iPhone now. Looks for up to `most` until it does.
    fn on_phone_internet(&self, _most: Duration) -> bool {
        false
    }
    /// What to tell when the network adapter of a plugged-in phone is turned off in Windows.
    fn adapter_off(&self) -> Option<&'static str> {
        None
    }
    /// `set_mode` shows no Windows prompt.
    fn admin_ready(&self) -> bool;
    /// The user said no to the last Windows prompt.
    fn admin_declined(&self) -> bool {
        false
    }
    /// The user agreed to a Windows prompt. Only ever called for an explicit yes.
    fn agree(&self);
    /// This phone was on our driver before this observer started, and nothing puts it back on Apple's when we exit.
    fn left_over(&self, _udid: &str) -> bool {
        false
    }
    /// Takes that on. Needs `admin_ready` or a yes.
    fn adopt(&self, _udid: &str) -> Result<()> {
        Ok(())
    }
    /// Returns once the new mode is confirmed.
    fn set_mode(&self, udid: &str, mode: UsbMode) -> Result<()>;

    fn eyes(&self, udid: &str) -> Arc<dyn Eyes>;
    fn device(&self, udid: &str) -> Arc<dyn Device>;
    fn reader(&self, udid: &str) -> vision::Reader;
    /// Text in this language (`de`, `en-US`) can be read on this PC.
    fn reads(&self, _language: &str) -> bool {
        true
    }
    fn heat(&self, udid: &str, heat: Heat);

    /// The name the phone shows for this PC.
    fn pc_name(&self) -> String;
    fn radio(&self) -> Radio;
    /// Makes this PC visible to phones. `pairing`: for the next minutes a new one may pair, if it is the one whose screen
    /// shows the code of that pairing.
    fn advertise(&self, pairing: Option<Shows>) -> Result<()>;
    /// The code both sides show while a phone pairs.
    fn pairing_code(&self) -> Option<String>;
    fn bonds(&self) -> Vec<Bond>;
    /// None while the radio is down.
    fn hands(&self, bond: &str) -> Option<Arc<dyn Hands>>;
    fn inbox(&self, bond: &str) -> Arc<dyn Messages>;
    /// The fast connection, for as long as somebody controls the phone.
    fn fast_link(&self, bond: &str, on: bool);
    /// Why this bond is dead, when there is enough evidence.
    fn stale(&self, bond: &str) -> Option<String>;
    fn restart_advertising(&self) -> Result<()>;
    /// A touch screen in place of the mouse, or the mouse again. Every phone connects anew, without pairing.
    fn touch_screen(&self, _on: bool) -> Result<()> {
        Err(Error::new(Code::BluetoothUnavailable, "This PC can't be a touch screen"))
    }
    /// Drops every Bluetooth device of the user.
    fn restart_radio(&self) -> Result<()>;
    /// Removes this PC's records of this one phone. Gives the names of records that may be its too, but were left:
    /// they are the user's to remove.
    fn forget(&self, udid: &str) -> Result<Vec<String>>;

    /// None: this observer offers no wireless option.
    fn wireless(&self) -> Option<Wireless> {
        None
    }
    /// Adds the firewall rule if it is missing, and lets a phone mirror to this PC. The `cabled` phones are told to
    /// answer over Wi-Fi too. The user agreed to all of it.
    fn start_wireless(&self, _cabled: &[String]) -> Result<()> {
        Err(Error::new(Code::NotPermitted, "This observer has no wireless option"))
    }
    /// Lets a phone pair for a few minutes that this PC doesn't know. The user agreed.
    fn pair_wireless(&self) {}
    fn stop_wireless(&self) {}
    /// Phone `id`, so far only seen over Wi-Fi, is the one known by `udid`: from now on it goes by that.
    fn same_phone(&self, _id: &str, _udid: &str) {}

    fn kept(&self, _udid: &str) -> Kept {
        Kept::default()
    }
    /// False: it could not be written down, and what was noted before still holds.
    fn keep(&self, _udid: &str, _k: Kept) -> bool {
        true
    }
    /// Grows each time this bond starts to listen: what was found out about the connection before is void.
    fn connection(&self, _bond: &str) -> u64 {
        0
    }

    /// Goes up each time this bond is paired anew: what [`Host::inbox`] gave before is given up then.
    fn pairings(&self, _bond: &str) -> u64 {
        0
    }

    /// What capture over the cable can't do without, and what isn't there or can't be loaded.
    fn missing_file(&self) -> Option<Missing> {
        None
    }

    /// The picture's size is known: what differs between iPhones can be set, unless it was learned before.
    fn fit(&self, _udid: &str, _width: u32, _height: u32) {}
    /// The way that the hands use now for "home" or "spotlight" is proven to work on this phone: worth keeping.
    fn learned(&self, _udid: &str, _what: &str) {}
    /// Whether this phone has Ctrl and Cmd swapped. None: not known yet.
    fn swapped(&self, _udid: &str) -> Option<bool> {
        Some(false)
    }
    fn set_swapped(&self, _udid: &str, _yes: bool) {}
    /// Presses a chord as if they were swapped or not, to find out.
    fn key_as(&self, _udid: &str, _chord: &str, _swapped: bool) -> Result<()> {
        Ok(())
    }
    /// Names of the installed apps by bundle id, which save the inbox a question each.
    fn know_apps(&self, _bond: &str, _names: Vec<(String, String)>) {}

    /// The time by which a user's yes runs out. A test moves it.
    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }

    /// The one-time code in a notification, if it has one.
    fn one_time_code(&self, title: &str, body: &str) -> Option<String>;

    fn link(&self, udid: &str) -> Option<Link>;
    fn set_link(&self, udid: &str, link: Option<Link>);
    /// Phones linked before, on USB or not.
    fn known(&self) -> Vec<String>;

    /// Last call: how to take Bluetooth down and put every phone back on Apple's driver. The steps `input` and
    /// `capture` have run before these. One that touches the phone's USB comes after all that may still hold it.
    fn shut_down(self: Arc<Self>) -> Vec<Step>;
}
