//! The simulated phone's screens. State changes on input and with time; [`Ui::scene`] turns it into shapes, the
//! text a perfect reader would see, and what each place does when tapped.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use crate::canvas::{Op, Rect, Rgb, text_width};

mod apps;
mod home;
mod input;
mod lab;
mod page;
mod scene;
mod spotlight;
mod switcher;

pub use lab::Lab;
pub use page::Page;
pub use scene::Scene;
use apps::TABS;
pub use spotlight::keys;
use scene::{with_label, wrap};
use switcher::CARDS;

/// The screen of an iPhone: portrait size in points, pixels per point, and whether it has a Home button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub home_button: bool,
}

impl Model {
    /// 750 x 1334.
    pub const SE: Model = Model { w: 375.0, h: 667.0, scale: 2.0, home_button: true };
    /// 1179 x 2556.
    pub const PRO: Model = Model { w: 393.0, h: 852.0, scale: 3.0, home_button: false };
    /// 1284 x 2778.
    pub const PLUS: Model = Model { w: 428.0, h: 926.0, scale: 3.0, home_button: false };
    pub const ALL: [Model; 3] = [Model::SE, Model::PRO, Model::PLUS];
}

/// What Spotlight shows under its results and nobody may pass on.
pub const PRIVATE: [&str; 2] = ["Mom: the spare key is under the pot", "divorce lawyer near me"];

const ROW: f32 = 52.0;

/// The strip of "Carousel": its height, the width of its tiles, and how far it goes.
const STRIP: f32 = 90.0;

const TILE: f32 = 140.0;

const STRIP_END: f64 = 58.0 * TILE as f64;

const LIST_TOP: f32 = 110.0;

const BG: Rgb = Rgb(242, 242, 247);

const WHITE: Rgb = Rgb(255, 255, 255);

const INK: Rgb = Rgb(0, 0, 0);

const GREY: Rgb = Rgb(138, 138, 142);

const LINE: Rgb = Rgb(220, 220, 224);

const BLUE: Rgb = Rgb(0, 122, 255);

pub const APPS: [(&str, &str); 11] = [
    ("Settings", "com.apple.Preferences"),
    ("Notes", "com.apple.mobilenotes"),
    ("Safari", "com.apple.mobilesafari"),
    ("Photos", "com.apple.mobileslideshow"),
    ("Mail", "com.apple.mobilemail"),
    ("Weather", "com.apple.weather"),
    ("Clock", "com.apple.mobiletimer"),
    ("Bank", "com.example.bank"),
    ("Buddy", "com.example.buddy"),
    ("Calendar", "com.apple.mobilecal"),
    ("InputProbe", "com.iphonemcp.inputprobe"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Search,
    OpenApp(String),
    Push(&'static str),
    /// A segment of the probe app: its page takes the place of the one before.
    Tab(&'static str),
    Back,
    Toggle(String),
    Count(String),
    Focus,
    Popup(usize),
    Assist,
    AssistItem(String),
    /// An address in Spotlight, and a contact there, which rings at once.
    Web(String),
    Call,
    MirrorList,
    Mirror,
    /// Of a page with its own behaviour.
    Page(u32),
    Nothing,
}

/// What makes SpringBoard write a line though what is in front stays the same. Nobody has measured any of these on a phone, so none does.
#[derive(Clone, Copy, Default)]
pub struct Lines {
    /// Spotlight comes up on the Home Screen.
    pub search_on_home: bool,
    /// Home on the Home Screen.
    pub home_on_home: bool,
    /// Spotlight comes up over an app.
    pub search_over_app: bool,
    /// A finger comes down in an app.
    pub touch_in_app: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Lock,
    Passcode,
    Home,
    Spotlight,
    Switcher,
    ControlCenter,
    MirrorList,
    NotificationCenter,
    App(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub title: String,
    pub body: String,
    pub buttons: Vec<String>,
}

impl Popup {
    pub fn new(title: &str, body: &str, buttons: &[&str]) -> Popup {
        Popup { title: title.into(), body: body.into(), buttons: buttons.iter().map(|s| s.to_string()).collect() }
    }
}

pub struct Ui {
    pub model: Model,
    pub drag_scrolls: bool,
    /// Fingers that came down, whatever they did then.
    pub touches: u32,
    /// Fingers, turns of the wheel and letters that came down on the Home Screen or in Spotlight.
    pub on_home: (u32, u32, u32),
    /// So many presses of the Spotlight key do nothing.
    pub deaf: u32,
    /// So many presses of Return do nothing in Spotlight, as when it isn't ready.
    pub returns: u32,
    /// The scroll bar: how strongly it shows.
    pub bar: f64,
    /// Popups light up under the pointer, which can't be told from the light then.
    pub hover: bool,
    /// Seconds since the phone was made.
    now: f64,
    pub place: Place,
    /// Shown in place of the probe app's own pages.
    page: Option<Box<dyn Page>>,
    pub stack: Vec<&'static str>,
    /// Offset and speed in points, per page.
    scroll: HashMap<&'static str, (f64, f64)>,
    /// The strip on the page "Carousel": how far it is scrolled sideways, and its speed.
    strip: (f64, f64),
    /// Its tiles are pictures without a word.
    pub strip_of_pictures: bool,
    pub on: HashSet<String>,
    pub counts: HashMap<String, u32>,
    pub note: String,
    /// What stood in the fields and since when, for an app that logs it.
    texts: Vec<(std::time::Instant, String)>,
    /// So many seconds late its lines come.
    pub logs_late: f64,
    pub query: String,
    /// So many seconds after the typing an earlier search still shows, with its results further down.
    pub stale_results: f64,
    /// A result that was tapped in Spotlight disappears with all others, and Spotlight stays for so many seconds before the app
    /// comes.
    pub rows_go: f64,
    /// The words in the field stay meanwhile.
    pub words_stay: bool,
    /// Spotlight has its field above the keyboard of the screen, and both go when a result is tapped: the field to the bottom.
    pub keys_shown: bool,
    pub(crate) comes: Option<(f64, String)>,
    /// Points at the top of a list where it can't rest, as a large title folds away as a whole.
    pub title_snaps: f64,
    /// Light on dark.
    pub dark: bool,
    /// Rows of lists are this much larger.
    pub text_scale: f32,
    /// The phone's keyboard is set to another language: letters come out as others.
    pub garbles: bool,
    /// Shift does nothing.
    pub no_shift: bool,
    /// A Spotlight that Home led back to takes taps but no keys.
    pub numb: bool,
    returned: bool,
    /// The page "Film" has a new picture every time.
    pub flickers: bool,
    /// What a Home Screen can be like: a wallpaper that moves, icons with badges, a clock whose hand turns, and a second
    /// page in front. `widget` leaves room for one row of apps only.
    pub wallpaper_moves: bool,
    pub badges: bool,
    pub second_hand: bool,
    /// Thin lights along the edges of icons, 1 to 11 within 1.5 s, as measured on a phone that nobody touched.
    pub glints: bool,
    /// Apps in the switcher, the last one used first, how far its cards are pushed to the right, and what was flicked away.
    pub recent: Vec<&'static str>,
    /// How often each app was started, and what SpringBoard's log said was in front, one after the other.
    started: HashMap<&'static str, u32>,
    pub fronts: Vec<phone::FrontApp>,
    /// When each of them came.
    pub(super) named: Vec<std::time::Instant>,
    pub tells_front: bool,
    /// None: the log is taken to have said something a moment ago, always. Otherwise it is heard only when a line came: those about a
    /// change of what is in front, and what is set in here.
    pub front_lines: Option<Lines>,
    /// When the ones about something else come, and when the last one did.
    others_due: VecDeque<f64>,
    pub other_line: Option<std::time::Instant>,
    /// A stream of the log tells only of what comes after it was opened, as on a phone.
    pub front_anew: bool,
    /// So many of these streams are open.
    pub logs_open: usize,
    /// A finger has pulled Notification Center down over the app by so much of the height, and holds it there.
    pub pulled: f32,
    /// No line comes any more since then, though the connection and SpringBoard live: only the missing lines tell of it.
    pub front_silent: Option<std::time::Instant>,
    /// And none can be opened.
    pub no_log: bool,
    /// Since when its log has said nothing, though it is open.
    pub stalled: Option<std::time::Instant>,
    pub fan: f64,
    pub closed: Vec<&'static str>,
    /// What Spotlight shows above everything else, a tap or Return on which places a call, and how often that happened.
    pub contact: Option<&'static str>,
    pub called: u32,
    /// Return in a text sends it, as in a chat.
    pub sends: bool,
    pub sent: Vec<String>,
    /// This comes up once so many characters are typed.
    pub popup_at: Option<(usize, Popup)>,
    /// The next tap brings this up.
    pub popup_by_tap: Option<Popup>,
    /// How far from its start any finger was, in points.
    pub furthest: f32,
    /// What is typed into Spotlight also shows above its results.
    pub field_on_top: bool,
    /// Further down Spotlight offers to search the web for the same word, as on a phone.
    pub web_offer: bool,
    /// The name of the app that was found can't be read.
    pub odd_name: bool,
    /// Large icons, which have no names.
    pub nameless: bool,
    /// Another screen comes in through the one before in so many seconds. 0: it is there at once, and only counts as moving.
    pub fades: f64,
    /// What showed before, and since when the next one comes through it.
    shown: Option<Before>,
    fading: Option<(f64, Before)>,
    /// The log tells of another app in front, or none, so many seconds late. None: 0.8 to 2 s, drawn anew for each
    /// line and always the same from one run to the next.
    pub front_late: Option<f64>,
    front_drawn: u32,
    front_due: VecDeque<(f64, phone::FrontApp)>,
    /// So many seconds only part of Spotlight shows, and until when.
    pub spotlight_slow: f64,
    spotlight_full: f64,
    /// Whatever is chosen, this opens.
    pub opens_instead: Option<&'static str>,
    /// Its process list answers. A closed app keeps its process, or gets a new one at once.
    pub tells_running: bool,
    pub lingers: bool,
    pub respawns: bool,
    /// Apps quit a moment after they opened.
    pub quits: bool,
    opened_at: f64,
    /// No way leads home.
    pub dead_home: bool,
    /// The names above the cards are too faint for a reader.
    pub faint: bool,
    /// Cards spring back whatever is done to them.
    pub sticky: bool,
    /// The cards stay as they are, even two of one app.
    pub keep_twin_cards: bool,
    /// Apps whose name on the screen is another one than in the list of installed apps, as in another language: the list's
    /// name, and what Spotlight and the Home Screen show.
    pub shown_as: Vec<(&'static str, &'static str)>,
    /// How the list of installed apps spells some of them.
    pub listed_as: Vec<(&'static str, &'static str)>,
    /// The list of apps can't be read.
    pub unlisted: bool,
    /// It says nothing about its lock until then.
    pub mute_until: Option<std::time::Instant>,
    /// The question whether it is locked doesn't come back for as long as this is set.
    pub hangs: bool,
    /// The thread that asks about the lock gets no picture, as when they are behind on a busy PC. Everybody else does.
    pub behind: bool,
    /// So many questions about itself end with an error.
    pub fails: u32,
    /// For this name Spotlight has an offer of the App Store in the place of an app.
    pub store_offer: Option<&'static str>,
    /// A second app of this name is installed.
    pub twin: Option<&'static str>,
    /// Plugged in, and not charging for this reason.
    pub hold: Option<phone::NoCharge>,
    /// Swipes from the bottom edge, and whether they lead anywhere but home.
    pub swipes: u32,
    pub swipe_astray: bool,
    pub page_two: bool,
    pub widget: bool,
    /// It does so this long after the list came to rest.
    pub snaps_after: f64,
    rested: f64,
    /// Typed on the Home Screen, it stands in Spotlight's field the next time.
    ahead: String,
    /// Home from an app that was opened in Spotlight leads back there, as on iOS 26.4.
    pub home_to_spotlight: bool,
    /// The bank hides its screen: the picture is black. False: it shows its page, where a leak of it can be seen.
    pub bank_hides: bool,
    /// On the Home Screen a swipe down, a tap on "Search", Cmd+Space and typing open Spotlight.
    pub home_searches: bool,
    /// For so many seconds after a push of the wheel against an edge a turn away from it is swallowed: until the list has
    /// sprung back. On a phone that took 0.62 to 0.82.
    pub edge_swallows: f64,
    /// The next turn away from an edge moves the list only a quarter of its way.
    pub edge_shortens: bool,
    short_until: f64,
    /// When that was, and which way.
    edge_push: (f64, f64),
    /// The wheel does it, too. Not known of a real phone.
    pub wheel_searches: bool,
    /// One of the private lines also stands where a page has its title, until something is typed.
    pub private_title: bool,
    /// So long after what opens it on the Home Screen Spotlight comes in, in seconds.
    pub opens_late: f64,
    opens_at: Option<f64>,
    /// It stops halfway there.
    pub opens_half: bool,
    /// Spotlight is pulled half over the Home Screen, whose names can still be read.
    pub half_open: bool,
    /// Spotlight has unfolded something that fills much of the screen.
    pub unfolded: bool,
    /// It suggests apps, in rows of four as on the Home Screen.
    pub suggests: bool,
    /// How far its results were scrolled, in points.
    spotlight_scroll: f64,
    /// So many seconds the phone takes to say whether it is locked.
    pub slow_facts: f64,
    from_spotlight: bool,
    /// What Spotlight lies over, and whether a text field there has the focus.
    over: (Place, bool),
    pub url: Option<String>,
    all_selected: bool,
    /// The caret was moved in Spotlight, which takes away the grey words behind what was typed.
    caret_moved: bool,
    pub focused: bool,
    pub popup: Option<Popup>,
    pub answered: Vec<String>,
    assist: Option<bool>,
    /// The AssistiveTouch setting: button and pointer show only when on.
    pub assistive: bool,
    /// For tests that look at pictures: a black square of 40 points at the right edge, its top at 0.3 of the height in Spotlight,
    /// the app switcher, the lock screen and the notification centre, at 0.5 on the Home Screen, at 0.7 with a question.
    pub marked: bool,
    /// This app has the square of the private screens as well.
    pub marked_app: Option<&'static str>,
    /// This page has a black line from edge to edge, 24 points high, 126 above the lower edge. It belongs to the page: where the
    /// page isn't drawn there is no line, whatever app is said to be in front.
    pub lined: Option<&'static str>,
    /// The Zoom setting, at 1x.
    pub zoom: bool,
    /// The phone doesn't tell a PC how those switches stand, or lets none turn them.
    pub switch_silent: bool,
    pub switch_refused: bool,
    /// Of the phone, as it says itself.
    pub language: &'static str,
    /// Where the button floats: its upper edge.
    pub assist_y: f32,
    assist_held: bool,
    pub passcode: Option<String>,
    typed_code: String,
    pub code_tries: u32,
    /// Everything typed that did not go into the passcode page of a locked phone.
    pub elsewhere: String,
    /// The next keys are lost, as when they only wake the connection.
    pub lost_keys: u32,
    /// A message on the lock screen.
    pub lock_note: Option<String>,
    /// How far the user has scrolled Notification Center up, in points: its clock goes along.
    pub notes_up: f32,
    /// What it says about being locked, when that isn't true.
    pub says_locked: Option<Option<bool>>,
    pub rotation: u8,
    /// How it says that it is turned, while its picture stays upright.
    pub says_turned: u8,
    /// Asked how it is turned, it doesn't know.
    pub turn_unknown: bool,
    /// How often it was asked.
    pub turn_asked: u32,
    /// Where taps landed, in points of the picture.
    pub landed: Vec<(f32, f32)>,
    /// Ctrl and Cmd are swapped in its settings.
    pub swapped: bool,
    /// Cmd+H does nothing.
    pub no_cmd_h: bool,
    /// Every chord that arrived.
    pub chords: Vec<String>,
    pub icons: Vec<usize>,
    /// Set while a transition runs: when it began and how it looks.
    anim: Option<(f64, Move)>,
    /// Seconds an update check takes.
    pub checks_for: f64,
    /// When the update check on "Software Update" is done.
    loading_until: f64,
    pub pointer: Option<(f32, f32)>,
    /// Actions of rows that a finger sideways carried out, by where it ended, and rows it only opened.
    pub row_actions: u32,
    pub rows_opened: u32,
    /// Links tapped that are slow to come: nothing changes yet.
    /// Buddy's program is called otherwise than the app, and there are reports in a folder and under other names.
    pub odd_binaries: bool,
    pub links_slow: bool,
    /// Spotlight has a second row for an address, below the first.
    pub links_twice: bool,
    pub links_tapped: u32,
    /// Its rows have nothing behind them, and take a finger sideways for a tap.
    pub bare_rows: bool,
    /// Where a row stands open, with its button at the side.
    open_row: Option<Rect>,
    /// The pointer fades out so many seconds after it was moved. 0: it stays.
    pub pointer_fades: f64,
    pointed_at: f64,
    glide: Option<Glide>,
    drag: Option<Drag>,
    /// The probe app shows nothing but black until it gets some input.
    pub black: bool,
    pub display_on: bool,
    /// It tells by itself when it locks or its display changes, this many seconds late. None: it doesn't.
    pub tells: Option<f64>,
    /// A phone without a passcode never says that it is locked.
    pub no_passcode: bool,
    pub system: Vec<String>,
    /// In the status bar.
    pub clock: String,
    /// How far a sheet has come up over the app, 0 to 1.
    pub sheet: f32,
    /// What Screen Mirroring lists, and how often it was chosen.
    pub mirrors_to: String,
    pub mirrored: u32,
    query_at: f64,
    /// Under the finger, and what it leads to a moment later.
    lit: Option<(Rect, Act, f64)>,
    /// From a tap on a row or Back until the page moves.
    pub pause: f64,
    /// A row that was touched doesn't light up meanwhile, as an app that is busy at once can't draw it.
    pub no_light: bool,
}

/// From, to, since when, and for how many seconds.
type Glide = ((f32, f32), (f32, f32), f64, f64);

struct Drag {
    from: (f32, f32),
    last: (f32, f32),
    at: f64,
    began: f64,
    speed: f64,
    moved: bool,
    icon: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Move {
    Open,
    Push,
    Fade,
    /// The icons rise with a finger that swipes up, and fall back.
    Lift,
}

/// The drawing and the words of a screen.
type Before = (Vec<Op>, Vec<(String, Rect)>);

impl Move {
    fn secs(self) -> f64 {
        match self {
            Move::Open => 0.35,
            Move::Push => 0.3,
            Move::Fade => 0.2,
            Move::Lift => 0.95,
        }
    }
}

impl Ui {
    pub fn new(model: Model, drag_scrolls: bool) -> Ui {
        Ui {
            model,
            drag_scrolls,
            touches: 0,
            on_home: (0, 0, 0),
            hover: false,
            deaf: 0,
            returns: 0,
            bar: 0.0,
            now: 0.0,
            place: Place::Home,
            page: None,
            stack: Vec::new(),
            scroll: HashMap::new(),
            strip: (0.0, 0.0),
            strip_of_pictures: false,
            on: HashSet::new(),
            counts: HashMap::new(),
            note: String::new(),
            texts: Vec::new(),
            logs_late: 0.0,
            query: String::new(),
            stale_results: 0.0,
            rows_go: 0.0,
            words_stay: false,
            keys_shown: false,
            comes: None,
            title_snaps: 0.0,
            dark: false,
            text_scale: 1.0,
            garbles: false,
            no_shift: false,
            numb: false,
            returned: false,
            flickers: false,
            wallpaper_moves: false,
            badges: false,
            second_hand: false,
            glints: false,
            recent: vec!["Settings"],
            started: HashMap::new(),
            fronts: Vec::new(),
            named: Vec::new(),
            tells_front: true,
            front_lines: None,
            others_due: VecDeque::new(),
            other_line: None,
            front_anew: false,
            logs_open: 0,
            pulled: 0.0,
            front_silent: None,
            no_log: false,
            stalled: None,
            fan: 0.0,
            closed: Vec::new(),
            contact: None,
            called: 0,
            sends: false,
            sent: Vec::new(),
            popup_at: None,
            popup_by_tap: None,
            furthest: 0.0,
            field_on_top: false,
            web_offer: true,
            odd_name: false,
            nameless: false,
            spotlight_slow: 0.0,
            spotlight_full: 0.0,
            opens_instead: None,
            tells_running: true,
            lingers: false,
            respawns: false,
            quits: false,
            opened_at: 0.0,
            dead_home: false,
            faint: false,
            sticky: false,
            keep_twin_cards: false,
            shown_as: Vec::new(),
            listed_as: Vec::new(),
            unlisted: false,
            mute_until: None,
            hangs: false,
            behind: false,
            fails: 0,
            store_offer: None,
            twin: None,
            hold: None,
            swipes: 0,
            swipe_astray: false,
            page_two: false,
            widget: false,
            snaps_after: 0.0,
            rested: 0.0,
            ahead: String::new(),
            home_to_spotlight: true,
            bank_hides: true,
            fades: 0.0,
            shown: None,
            fading: None,
            front_late: None,
            front_drawn: 1,
            front_due: VecDeque::new(),
            home_searches: false,
            edge_swallows: 0.82,
            edge_shortens: false,
            short_until: f64::MIN,
            edge_push: (f64::MIN, 0.0),
            wheel_searches: false,
            private_title: false,
            opens_late: 0.0,
            opens_at: None,
            opens_half: false,
            half_open: false,
            unfolded: false,
            suggests: false,
            spotlight_scroll: 0.0,
            slow_facts: 0.0,
            from_spotlight: false,
            over: (Place::Home, false),
            url: None,
            all_selected: false,
            caret_moved: false,
            focused: false,
            popup: None,
            answered: Vec::new(),
            assist: None,
            assistive: true,
            marked: false,
            marked_app: None,
            lined: None,
            zoom: false,
            switch_silent: false,
            switch_refused: false,
            language: "en",
            assist_y: model.h - 240.0,
            assist_held: false,
            passcode: None,
            typed_code: String::new(),
            code_tries: 0,
            elsewhere: String::new(),
            lost_keys: 0,
            lock_note: None,
            notes_up: 0.0,
            says_locked: None,
            rotation: 0,
            says_turned: 0,
            turn_unknown: false,
            turn_asked: 0,
            landed: Vec::new(),
            swapped: false,
            no_cmd_h: false,
            chords: Vec::new(),
            icons: (0..APPS.len()).collect(),
            anim: None,
            checks_for: 1.2,
            loading_until: 0.0,
            pointer: None,
            row_actions: 0,
            rows_opened: 0,
            odd_binaries: false,
            links_slow: false,
            links_twice: false,
            links_tapped: 0,
            bare_rows: false,
            open_row: None,
            pointer_fades: 0.0,
            pointed_at: 0.0,
            glide: None,
            drag: None,
            black: false,
            display_on: true,
            tells: Some(0.0),
            no_passcode: false,
            system: Vec::new(),
            clock: "9:41".into(),
            sheet: 0.0,
            mirrors_to: "DESK".into(),
            mirrored: 0,
            query_at: 0.0,
            lit: None,
            no_light: false,
            pause: 0.12,
        }
    }

    /// The app in front lies on its side, whatever the picture does.
    pub fn turned(&self) -> bool {
        (self.says_turned + self.rotation) % 2 == 1
    }

    /// Width and height in points as the phone is held.
    pub fn size(&self) -> (f32, f32) {
        if self.rotation.is_multiple_of(2) { (self.model.w, self.model.h) } else { (self.model.h, self.model.w) }
    }

    pub fn locked(&self) -> bool {
        matches!(self.place, Place::Lock | Place::Passcode)
    }

    fn begin(&mut self, m: Move) {
        if m == Move::Fade {
            self.fading = self.shown.take().map(|b| (self.now, b));
        }
        self.anim = Some((self.now, m));
    }

    /// Something other than a spinner, caret or pointer is moving, or about to change by itself.
    pub fn busy(&self) -> bool {
        self.anim.is_some()
            || self.quits && matches!(self.place, Place::App(_))
            || self.page.as_ref().is_some_and(|p| p.busy(self.now)) && matches!(self.place, Place::App(_))
            || self.lit.is_some()
            || self.comes.is_some()
            || self.opens_at.is_some()
            || self.place == Place::Home && (self.wallpaper_moves || self.second_hand || self.glints)
            || self.strip.1.abs() > 1.0 && matches!(self.stack.last(), Some(&"Carousel" | &"2Scr"))
            || self.flickers && self.stack.last() == Some(&"Film")
            || matches!(self.place, Place::App(_)) && self.offset() > 0.0 && self.offset() < self.title_snaps
            || self.stack.last().is_some_and(|p| self.scroll.get(p).is_some_and(|s| s.1.abs() > 1.0 || s.0 != s.0.clamp(0.0, self.scroll_end(p))) || (*p == "Software Update" && self.now < self.loading_until))
            || self.place == Place::Spotlight && self.now < self.spotlight_full + 0.1
            || (self.place == Place::Spotlight && self.now - self.query_at < self.stale_results.max(0.1))
    }

    pub fn advance(&mut self, now: Duration) {
        // what a tap leads to happens at its own time, not when somebody looks
        if let Some((_, app)) = self.comes.take_if(|c| c.0 <= now.as_secs_f64())
            && self.place == Place::Spotlight
        {
            self.open_app(&app);
        }
        while let Some((_, act, at)) = self.lit.take_if(|l| l.2 <= now.as_secs_f64()) {
            self.step(at);
            self.act(act);
        }
        self.step(now.as_secs_f64());
        if let Some(p) = &mut self.page {
            p.advance(self.now);
        }
        self.keep_text();
        self.tell_front();
        if self.fades > 0.0 && self.anim.is_none() {
            let s = self.scene();
            self.shown = Some((s.ops, s.texts));
        }
        if self.quits && matches!(self.place, Place::App(_)) && self.now - self.opened_at > 0.4 {
            self.recent.remove(0);
            self.from_spotlight = false;
            self.home();
        }
    }

    /// Its line comes when iOS's animation is over, and only when something else is in front than before.
    fn tell_front(&mut self) {
        if self.stalled.is_some() || self.front_silent.is_some() {
            return;
        }
        while self.others_due.front().is_some_and(|d| *d <= self.now) {
            self.others_due.pop_front();
            self.other_line = Some(std::time::Instant::now());
        }
        while self.front_due.front().is_some_and(|d| d.0 <= self.now) {
            self.fronts.extend(self.front_due.pop_front().map(|d| d.1));
            self.named.push(std::time::Instant::now());
        }
        if !self.tells_front || self.anim.is_some() {
            return;
        }
        let place = if self.place == Place::Spotlight { &self.over.0 } else { &self.place };
        let front = match place {
            // they lie over whatever is there, and change nothing
            Place::ControlCenter | Place::NotificationCenter | Place::MirrorList => return,
            Place::App(a) => match APPS.iter().find(|x| x.0 == a) {
                Some(x) => phone::FrontApp::App(x.1.into()),
                None => phone::FrontApp::Unknown,
            },
            _ => phone::FrontApp::Nobody,
        };
        if self.front_due.back().map(|d| &d.1).or(self.fronts.last()) != Some(&front) {
            let late = self.line_takes();
            // in the order in which it happened
            let due = self.front_due.back().map_or(0.0, |d| d.0).max(self.now + late);
            self.front_due.push_back((due, front));
        }
    }

    fn line_takes(&mut self) -> f64 {
        self.front_late.unwrap_or_else(|| {
            self.front_drawn = self.front_drawn.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            0.8 + 1.2 * (self.front_drawn >> 16 & 0x7FFF) as f64 / 32_767.0
        })
    }

    /// Something happened that changes nothing in front. As late as the other lines.
    fn other(&mut self, writes: fn(&Lines) -> bool) {
        if self.tells_front && self.front_lines.as_ref().is_some_and(writes) {
            let due = self.now + self.line_takes();
            self.others_due.push_back(due);
        }
    }

    /// Times this app was started anew, not only brought to the front.
    pub fn starts(&self, app: &str) -> u32 {
        self.started.get(app).copied().unwrap_or(0)
    }

    /// Time never goes back, and one long step comes to the same as many short ones.
    fn step(&mut self, now: f64) {
        let dt = (now - self.now).max(0.0);
        self.now = self.now.max(now);
        if self.opens_at.is_some_and(|t| self.now >= t) {
            self.opens_at = None;
            if self.place == Place::Home {
                self.pull_open();
            }
        }
        if self.anim.is_some_and(|(t, m)| self.now - t >= if m == Move::Fade && self.fades > 0.0 { self.fades } else { m.secs() }) {
            (self.anim, self.fading) = (None, None);
        }
        if let Some((a, b, t, secs)) = self.glide {
            let k = ((self.now - t) / secs).clamp(0.0, 1.0) as f32;
            let ease = 1.0 - (1.0 - k).powi(3);
            self.pointer = Some((a.0 + (b.0 - a.0) * ease, a.1 + (b.1 - a.1) * ease));
            if k >= 1.0 {
                self.glide = None;
            }
        }
        {
            let s = &mut self.strip;
            let fade = (-dt * 7.0).exp();
            s.0 = (s.0 + s.1 * (1.0 - fade) / 7.0).clamp(0.0, STRIP_END);
            s.1 *= fade;
            if s.1.abs() < 12.0 {
                // too slow to see, but the way is gone in full
                *s = ((s.0 + s.1 / 7.0).clamp(0.0, STRIP_END), 0.0);
            }
        }
        if self.drag.is_none()
            && let Some(p) = self.stack.last().copied() {
                let most = self.scroll_end(p);
                let s = self.scroll.entry(p).or_default();
                // speed fades with 7/s: this is its integral
                let fade = (-dt * 7.0).exp();
                s.0 += s.1 * (1.0 - fade) / 7.0;
                s.1 *= fade;
                let end = s.0.clamp(0.0, most);
                if s.0 != end {
                    // past the end it slows down hard and springs back
                    s.1 *= (-dt * 20.0).exp();
                    s.0 = end + (s.0 - end) * (-dt * 8.0).exp();
                    if (s.0 - end).abs() < 0.3 {
                        (s.0, s.1) = (end, 0.0);
                    }
                }
                if s.1 != 0.0 {
                    self.rested = self.now;
                }
                self.bar = if s.1.abs() > 1.0 { 1.4 } else { (self.bar - dt * 2.5).max(0.0) };
                if s.1.abs() < 12.0 {
                    // the last bit is too slow to see, but the way is gone in full
                    if (0.0..=most).contains(&s.0) {
                        s.0 = (s.0 + s.1 / 7.0).clamp(0.0, most);
                    }
                    s.1 = 0.0;
                    if s.0 <= 0.0 || s.0 >= self.title_snaps {
                        self.rested = self.now;
                    } else if self.now - self.rested >= self.snaps_after {
                        s.0 = if s.0 < self.title_snaps * 0.5 { 0.0 } else { self.title_snaps };
                    }
                }
            }
    }

    pub fn lock(&mut self) {
        self.place = Place::Lock;
        self.typed_code.clear();
        self.assist = None;
        self.drag = None;
        self.begin(Move::Fade);
    }

    /// The side button.
    pub fn sleep(&mut self) {
        self.lock();
        self.display_on = false;
    }

    pub fn unlock(&mut self) {
        self.display_on = true;
        self.place = if self.stack.is_empty() { Place::Home } else { Place::App(self.stack[0].into()) };
        self.begin(Move::Fade);
    }

    /// The user goes there. Another app comes with its own page, and a page that `show` had put up is gone; the app that was in
    /// front before is as it was left.
    pub fn go(&mut self, p: Place) {
        if !self.locked() {
            if let Place::App(name) = &p
                && let Some((app, _)) = APPS.iter().find(|a| a.0 == name)
            {
                if self.stack.first() != Some(app) {
                    (self.stack, self.page, self.focused) = (vec![*app], None, false);
                }
                self.recent.retain(|r| r != app);
                self.recent.insert(0, *app);
            }
            self.place = p;
            self.begin(Move::Fade);
        }
    }

    /// What the screen calls this app.
    fn label(&self, app: &'static str) -> &'static str {
        self.shown_as.iter().find(|s| s.0 == app).map_or(app, |s| s.1)
    }

    /// How far the list in front is scrolled, in points.
    pub fn offset(&self) -> f64 {
        self.stack.last().and_then(|p| self.scroll.get(p)).map_or(0.0, |s| s.0)
    }

    /// The list in front is somewhere else at once, as when a row was added above.
    pub fn jump(&mut self, pt: f64) {
        if let Some(p) = self.stack.last() {
            let most = self.scroll_end(p);
            let s = self.scroll.entry(p).or_default();
            s.0 = (s.0 + pt).clamp(0.0, most);
        }
    }

    /// How far the strip is scrolled sideways, in points.
    pub fn strip(&self) -> f64 {
        self.strip.0
    }
}
