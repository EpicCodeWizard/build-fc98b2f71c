//! Questions that iOS itself puts over the screen, above all "Trust This Computer?". It is told apart by its words in
//! every language iOS has; other questions by how two buttons stand under a text, which works in any language.
//!
//! While the Trust question is up, nothing is sent to the phone: whether to trust this PC is the user's to say. It can
//! also show although the phone trusts this PC already, mostly when a capture starts. Then the connection is renewed
//! once, which was seen to clear it, and what came of it is told.

use std::sync::{Arc, OnceLock};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use phone::{Carried, Characters, Fingers, Frame, Grip, Hands, Hold, Point, Seen, VideoState};
use proto::*;
use vision::{TextLine, similarity};

use crate::pass::Pass;
use crate::unit::Unit;
use crate::{Core, lock};

/// A question that shows this soon after capture started was there before, or came with it.
const START: Duration = Duration::from_secs(60);
/// Looks at the first pictures of a capture. Later ones are read for other reasons anyway.
const LOOKS: u8 = 3;
/// Between two renewals of the connection, whatever happens.
const AGAIN: Duration = Duration::from_secs(600);
/// For the phone to come back and take our pair record. It took 1.3 s on one phone.
const BACK: Duration = Duration::from_secs(12);
/// For the picture of this moment, on a PC that is busy.
const LATE: Duration = Duration::from_secs(1);
/// A picture that differs from the one read last in less than this part of it has no new question: that covers a good
/// deal of the screen and dims the rest. A guess with room; the pointer and a caret stay far below it.
const LITTLE: f32 = 0.05;
/// How long the new picture has to stay without the question.
const GONE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Question {
    Trust,
    /// Some other question, or one in a language that can't be read.
    Other,
}

/// Header, Trust, Don't Trust, and the title over the passcode that follows (empty where it doesn't name the PC). From
/// iOS 26.1's Pairing.strings, as published in github.com/kishikawakatsumi/applelocalization-tools.
#[rustfmt::skip]
const WORDS: &[(&str, &str, &str, &str)] = &[
    ("Trust This Computer?", "Trust", "Don’t Trust", "Enter Device Passcode to Trust This Computer"),
    ("الوثوق بهذا الكمبيوتر؟", "الوثوق", "عدم الوثوق", "أدخل رمز دخول الجهاز للوثوق بهذا الكمبيوتر"),
    ("Да стане ли този компютър доверен?", "Довери се", "Не се доверявай", "Въведете кода на устройството, за да стане този компютър доверен"),
    ("এই কম্পিউটারটি কি বিশ্বস্ত?", "বিশ্বাস করুন", "অনুমতি দেবেন না", "এই কম্পিউটারকে বিশ্বাস করতে ডিভাইস পাসকোড লিখুন"),
    ("Vols confiar en l’ordinador?", "Confia‑hi", "No hi confiïs", "Introdueix el codi del dispositiu per confiar en aquest ordinador."),
    ("Důvěřovat tomuto počítači?", "Důvěřovat", "Nedůvěřovat", "Chcete-li počítači důvěřovat, zadejte kód k zařízení"),
    ("Godkend denne computer?", "Godkend", "Godkend ikke", "Skriv enhedskoden for at godkende denne computer"),
    ("Diesem Computer vertrauen?", "Vertrauen", "Nicht vertrauen", "Gerätecode eingeben, um diesem Computer zu vertrauen"),
    ("Να θεωρείται αξιόπιστος αυτός ο υπολογιστής;", "Αξιόπιστος", "Μη αξιόπιστος", "Εισαγάγετε τον κωδικό συσκευής για να γίνει αξιόπιστος ο υπολογ."),
    ("¿Confiar en este ordenador?", "Confiar", "No confiar", "Introduce el código del dispositivo para confiar en este ordenador"),
    ("¿Confiar en esta computadora?", "Confiar", "No confiar", "Ingresa el código del dispositivo para confiar en esta computadora"),
    ("Luotatko tähän tietokoneeseen?", "Luota", "Älä luota", "Luota tietokoneeseen syöttämällä laitteen pääsykoodi"),
    ("Faire confiance à cet ordinateur ?", "Oui", "Non", "Saisissez le code de l’appareil pour faire confiance à cet ordinateur."),
    ("Faire confiance à cet ordinateur?", "Se fier", "Ne pas se fier", "Entrez le code de l’appareil pour faire confiance à cet ordinateur."),
    ("આ કંપ્યૂટર પર ભરોસો મૂકીએ?", "ભરોસો કરો", "ભરોસો ન કરો", "આ કંપ્યૂટર પર ભરોસો મૂકવા માટે ડિવાઇસ પાસકોડ એંટર કરો"),
    ("לתת אמון במחשב זה?", "מתן אמון", "לא לתת אמון", "יש להזין את קוד הגישה של המכשיר כדי לתת אמון במחשב זה"),
    ("इस कंप्यूटर पर भरोसा करें?", "भरोसा करें", "भरोसा न करें", "इस कंप्यूटर पर भरोसा करने के लिए डिवाइस पासकोड दर्ज करें"),
    ("Vjerovati ovom računalu?", "Vjeruj", "Nemoj vjerovati", "Unesite šifru uređaja ako želite vjerovati ovom računalu"),
    ("Megbízik ebben a számítógépben?", "Megbízható", "Nem megbízható", "Megbízható számítógép beállítása jelkód megadásával"),
    ("Percayai Komputer Ini?", "Percayai", "Jangan Percayai", "Masukkan Kode Sandi Perangkat Untuk Memercayai Komputer Ini"),
    ("Vuoi autorizzare questo computer?", "Autorizza", "Non autorizzare", "Per autorizzare questo computer, inserisci il codice"),
    ("このコンピュータを 信頼しますか?", "信頼", "信頼しない", "このコンピュータを信頼するには、デバイスのパスコードを入力"),
    ("Осы компьютерді сенімді деп белгілеу қажет пе?", "Сенімді деп белгілеу", "Сенімді деп белгілемеу", "Осы компьютерді сенімді деп белгілеу үшін құрылғы құпиякодын енгізіңіз"),
    ("ಈ ಕಂಪ್ಯೂಟರ್ ಅನ್ನು ನಂಬಬೇಕೆ?", "ವಿಶ್ವಾಸವಿಡಿ", "ನಂಬಬೇಡಿ", "ಈ ಕಂಪ್ಯೂಟರ್ ಅನ್ನು ನಂಬಲು ಸಾಧನದ ಪಾಸ್‌ಕೋಡ್ ಅನ್ನು ನಮೂದಿಸಿ"),
    ("이 컴퓨터를 신뢰하겠습니까?", "신뢰", "신뢰하지 않음", "이 컴퓨터를 신뢰하려면 기기 암호 입력"),
    ("Patvirtinti šį kompiuterį kaip patikimą?", "Patvirtinti kaip patikimą", "Nepatvirtinti kaip patikimo", "Įveskite įrenginio prieigos kodą, kad patvirtintumėte šį kompiuterį kaip patikimą"),
    ("ഈ കമ്പ്യൂട്ടർ വിശ്വാസയോഗ്യമാണോ?", "വിശ്വസിക്കൂ", "വിശ്വസിക്കുന്നില്ല", "കമ്പ്യൂട്ടറിനെ വിശ്വസ്തമാക്കാൻ ഡിവൈസ് പാസ്കോഡ് നൽകൂ"),
    ("हा संगणक विश्वसनीय आहे?", "विश्वास ठेवा", "विश्वास ठेऊ नका", "ह्या संगणकावर विश्वास ठेवण्यासाठी डिव्हाइस पासकोड प्रविष्ट करा"),
    ("Percaya Komputer Ini?", "Percaya", "Jangan Percaya", "Masukkan Kod Laluan Peranti untuk Mempercayai Komputer Ini"),
    ("Vertrouw je deze computer?", "Vertrouw", "Vertrouw niet", "Voer toegangscode in om deze computer te vertrouwen"),
    ("Vil du godkjenne maskinen?", "Godkjenn", "Ikke godkjenn", "Oppgi enhetskoden for å godkjenne denne maskinen"),
    ("ଏହି କମ୍ପ‍୍ୟୁଟର୍‌କୁ ଭରସା କରୁଛନ୍ତି?", "ଭରସା କରନ୍ତୁ", "ଭରସା କରନ୍ତୁ ନାହିଁ", "ଏହି କମ୍ପ‍୍ୟୁଟର୍ ଉପରେ ଭରଷା କରିବା ପାଇଁ ଡିଭାଇସ୍‌ ପାସ୍‌କୋଡ୍‌ ଲେଖନ୍ତୁ"),
    ("ਕੀ ਇਹ ਕੰਪਿਊਟਰ ਭਰੋਸੇਯੋਗ ਹੈ?", "ਭਰੋਸੇਯੋਗ ਹੈ", "ਯਕੀਨ ਨਾ ਕਰੋ", "ਇਸ ਕੰਪਿਊਟਰ ਦੀ ਭਰੋਸੇਯੋਗਤਾ ਦਰਸਾਉਣ ਲਈ ਡਿਵਾਈਸ ਦਾ ਪਾਸਕੋਡ ਭਰੋ"),
    ("Ufać temu komputerowi?", "Zaufaj", "Nie ufaj", "Aby zaufać komputerowi, podaj kod tego urządzenia"),
    ("Confiar Neste Computador?", "Confiar", "Não Confiar", "Digite o Código do Dispositivo para Confiar Neste Computador"),
    ("Autorizați computerul?", "Autorizați", "Nu autorizați", "Pentru a autoriza computerul, tastați codul dispozitivului"),
    ("Доверять этому компьютеру?", "Доверять", "Не доверять", ""),
    ("Dôverovať tomuto počítaču?", "Dôverovať", "Nedôverovať", "Ak chcete dôverovať počítaču, zadajte kód zariadenia"),
    ("Želite dodati ta računalnik med zaupanja vredne računalnike?", "Zaupaj", "Ne zaupaj", "Vnesite kodo za dostop naprave, da ta računalnik dodate med zaupanja vredne"),
    ("Vill du lita på den här datorn?", "Lita på", "Lita inte på", "Ange lösenkoden till enheten om du vill lita på den här datorn"),
    ("இந்த கம்ப்யூட்டர் நம்பகமானதா?", "நம்பகமானது", "நம்ப வேண்டாம்", "இந்த கம்ப்யூட்டர் நம்பகமானது எனக் குறிக்க பாஸ்கோடை உள்ளிடவும்"),
    ("ఈ కంప్యూటర్‌ను విశ్వసించాలా?", "విశ్వసించండి", "విశ్వసించవద్దు", "ఈ కంప్యూటర్‌ను విశ్వసించడానికి డివైజ్ పాస్‌కోడ్‌ను నమోదు చేయండి"),
    ("เชื่อถือคอมพิวเตอร์เครื่องนี้หรือไม่", "เชื่อถือ", "ไม่เชื่อถือ", "ป้อนรหัสของอุปกรณ์เพื่อเชื่อถือคอมพิวเตอร์เครื่องนี้"),
    ("Bu Bilgisayara Güvenilsin mi?", "Güven", "Güvenme", "Bu Bilgisayara Güvenmek İçin Aygıt Parolasını Girin"),
    ("Довіряти цьому компʼютеру?", "Довіряти", "Не довіряти", "Введіть код допуску пристрою, щоб довіряти цьому компʼютеру"),
    ("اس کمپیوٹر پر اعتبار کیا جائے؟", "اعتبار کریں", "اعتبار نہ کریں", "اس کمپیوٹر پر اعتبار کرنے کے لیے ڈیوائس کا پاس کوڈ درج کریں"),
    ("Tin cậy Máy tính này?", "Tin cậy", "Không tin cậy", "Nhập mật mã của thiết bị để tin cậy máy tính này"),
    ("要信任此电脑吗？", "信任", "不信任", "输入设备密码以信任此电脑"),
    ("信任這部電腦？", "信任", "不信任", "輸入裝置密碼以信任此電腦"),
];

/// Buttons of other questions, in English.
const BUTTONS: [&str; 14] = ["OK", "Allow", "Don't Allow", "Allow Once", "Allow While Using App", "Trust", "Don't Trust", "Cancel", "Not Now", "Close", "Pair", "Dismiss", "Later", "Continue"];

/// A text with its letters in order, to rule out almost every other text without comparing the two for real. This runs on
/// every screen that is read, and doing all of it for real took 125 ms.
struct Known {
    text: String,
    letters: Vec<char>,
}

impl Known {
    fn new(text: &str) -> Known {
        // a bit coarser than what `similarity` takes for the same
        let mut letters: Vec<char> = text.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !"\u{2018}\u{2019}\u{2010}\u{2011}\u{2013}?¿".contains(*c)).map(|c| match c {
            'i' | 'l' | '1' | '|' | 'í' | 'ı' => 'l',
            '0' => 'o',
            c => c,
        }).collect();
        letters.sort_unstable();
        Known { text: text.into(), letters }
    }

    fn like(&self, o: &Known, least: f32) -> bool {
        let (a, b) = (&self.letters, &o.letters);
        // no fewer edits than letters that the longer one has to itself; a tenth is left for other foldings
        let need = (a.len().max(b.len()) as f32 * (least - 0.1)) as usize;
        if a.is_empty() || b.is_empty() || a.len().min(b.len()) < need {
            return false;
        }
        let (mut i, mut j, mut both) = (0, 0, 0);
        while i < a.len() && j < b.len() {
            match a[i].cmp(&b[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => (i, j, both) = (i + 1, j + 1, both + 1),
            }
        }
        both >= need && similarity(&self.text, &o.text) >= least
    }
}

struct Language {
    header: Known,
    buttons: [Known; 4],
    code: Known,
}

/// The tables above, prepared once.
fn known() -> &'static (Vec<Language>, Vec<Known>) {
    static ALL: OnceLock<(Vec<Language>, Vec<Known>)> = OnceLock::new();
    ALL.get_or_init(|| {
        let language = |(header, yes, no, code): &(&str, &str, &str, &str)| Language {
            header: Known::new(header),
            // both buttons may be read as one line
            buttons: [Known::new(yes), Known::new(no), Known::new(&format!("{no} {yes}")), Known::new(&format!("{yes} {no}"))],
            code: Known::new(code),
        };
        (WORDS.iter().map(language).collect(), BUTTONS.iter().map(|b| Known::new(b)).collect())
    })
}

/// `size` is the picture's.
pub(crate) fn question(lines: &[TextLine], size: (f32, f32)) -> Option<Question> {
    let (w, h) = size;
    let mut v: Vec<&TextLine> = lines.iter().filter(|l| l.bounds.y > 0.12 * h && l.bounds.bottom() < 0.88 * h && !l.text.trim().is_empty()).collect();
    v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    if v.is_empty() {
        return None;
    }
    // a header may take up to three lines
    let join = |w: &[&TextLine]| Known::new(&w.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "));
    let joined: Vec<Known> = (1..=3).flat_map(|n| v.windows(n).map(join)).collect();
    let single = &joined[..v.len()];
    let (languages, others) = known();
    let trust = languages.iter().any(|l| {
        single.iter().any(|t| l.buttons.iter().any(|b| b.like(t, 0.85))) && joined.iter().any(|t| l.header.like(t, 0.85)) || joined.iter().any(|t| l.code.like(t, 0.9))
    });
    if trust {
        return Some(Question::Trust);
    }
    let inside = |l: &TextLine| l.bounds.y > 0.25 * h && l.bounds.bottom() < 0.8 * h;
    let mid: Vec<_> = v.iter().filter(|l| inside(l)).collect();
    let button = v.iter().zip(single).any(|(l, t)| inside(l) && others.iter().any(|b| b.like(t, 0.95)));
    if button || mid.iter().any(|a| mid.iter().any(|b| pair(a, b, &v, w))) {
        return Some(Question::Other);
    }
    None
}

/// Two short texts side by side, as far left of the middle as right of it, the one a longer form of the other as in "No
/// confiar" and "Confiar", with text right above that stays between their outer edges and nothing beside them.
fn pair(a: &TextLine, b: &TextLine, all: &[&TextLine], w: f32) -> bool {
    let ((ax, ay), (bx, by)) = (a.bounds.center(), b.bounds.center());
    let high = a.bounds.h.max(b.bounds.h);
    if ax >= bx || (ay - by).abs() > high / 2.0 || (ax + bx - w).abs() > 0.06 * w || !(0.15 * w..0.6 * w).contains(&(bx - ax)) {
        return false;
    }
    let (long, short) = if a.text.chars().count() >= b.text.chars().count() { (a, b) } else { (b, a) };
    let (long, short) = (long.text.trim().to_lowercase(), short.text.trim().to_lowercase());
    if long == short || !long.contains(&short) || long.chars().count() > 24 {
        return false;
    }
    let row = all.iter().filter(|l| (l.bounds.center().1 - ay).abs() < high).count();
    let above = all.iter().any(|l| {
        let gap = ay - l.bounds.bottom();
        gap > 0.0 && gap < 6.0 * high && l.bounds.x > 0.08 * w && l.bounds.x + l.bounds.w < 0.92 * w
    });
    row == 2 && above
}

/// What is known about questions on one phone's screen.
#[derive(Default)]
pub(crate) struct Asks {
    /// The picture that was read last, and what it showed.
    read: Option<(u64, Option<Question>)>,
    /// That picture, to tell whether a newer one has to be read.
    seen: Option<Frame>,
    /// When capture started, and how often its first pictures were looked at.
    start: Option<Instant>,
    looks: u8,
    renewed: Option<Instant>,
}

impl Asks {
    pub fn started(&mut self) {
        (self.start, self.looks) = (Some(Instant::now()), 0);
    }

    pub fn knows(&self, id: u64) -> bool {
        self.read.is_some_and(|r| r.0 == id)
    }

    pub fn saw(&mut self, f: &Frame, q: Option<Question>) {
        let id = f.id();
        if self.read.is_none_or(|r| r.0 <= id) {
            self.seen = Some(f.clone());
            if q == Some(Question::Trust) && self.read.and_then(|r| r.1) != q {
                let since = self.start.map_or("at an unknown time".into(), |s| format!("{} ms after capture was asked for", s.elapsed().as_millis()));
                tracing::warn!("trust: the phone's screen shows the Trust question, seen {since}");
            }
            self.read = Some((id, q));
        }
    }

    pub fn now(&self) -> Option<Question> {
        self.read.and_then(|r| r.1)
    }

    fn starting(&self) -> bool {
        self.start.is_some_and(|s| s.elapsed() < START)
    }
}

fn error(trusted: bool, renewed: bool) -> Error {
    let why = match (trusted, renewed) {
        (true, true) => ", although it already trusts this PC. Renewing the USB connection did not help",
        (true, false) => ", although it already trusts this PC",
        _ => "",
    };
    // iOS shows it at some starts of a capture to a PC it trusts, and takes it away again by itself
    let what = match (trusted, renewed) {
        (true, false) => "Don't tap anything: the question goes away by itself. Try again in a moment",
        (true, true) => "If the question is still on the iPhone, run `iphone-mcp.exe stop` on the PC and ask again. Tap Trust only if it stays after that, too",
        _ => "Answer the question on the iPhone: tap Trust, and enter the passcode if it asks",
    };
    Error::new(Code::PhoneNotReady, format!("The iPhone shows the question \"Trust This Computer?\"{why}. Input has stopped until it is gone")).user(what)
}

const CLEARED: &str = "The iPhone showed the question \"Trust This Computer?\" although it already trusts this PC. The USB connection was renewed once, and the question is gone";

impl Unit {
    /// The Trust question is on the screen now. A picture that nobody has read yet is read for this: reading ahead waits
    /// for the screen to rest, and gives up when the next picture comes.
    pub(crate) fn trust_question(&self) -> bool {
        let shown = |a: &Asks| a.now() == Some(Question::Trust);
        if !shown(&lock(&self.asks)) {
            let Some(f) = self.eyes.latest() else { return false };
            // the passcode page and the app switcher are not read for anything. Spotlight is: `home` and `open_app` go
            // through it, and nothing but whether there is a question comes out of this
            if self.eyes.state() == VideoState::Black || self.veiled() {
                return false;
            }
            let seen = lock(&self.asks).seen.clone();
            if seen.is_none_or(|s| s.id() < f.id() && crate::exec::share(&s, &f) >= LITTLE) {
                let _ = self.read(&f);
            }
            return shown(&lock(&self.asks));
        }
        // it may be gone since
        // while the pictures are behind there is none, and that doesn't say the question is still there
        let end = Instant::now() + LATE;
        let now = loop {
            match self.eyes.latest() {
                None if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                f => break f,
            }
        };
        // the picture that was read is the newest one, but the next may be on its way
        let known = |f: &Frame| lock(&self.asks).knows(f.id());
        let next = now.and_then(|f| if known(&f) { self.eyes.newer(f.id(), self.cfg.pace.still) } else { Some(f) });
        if let Some(f) = next {
            let _ = self.read(&f);
        }
        shown(&lock(&self.asks))
    }

    /// Reads one of the first pictures of a capture.
    fn look_at_start(&self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        let f = self.picture(cancelled)?;
        {
            let mut a = lock(&self.asks);
            if !a.starting() || a.looks >= LOOKS || a.read.is_some_and(|r| r.0 == f.id()) {
                return Ok(());
            }
            a.looks += 1;
        }
        if self.eyes.state() != VideoState::Black && !self.private.load(Relaxed) {
            let _ = self.read(&f);
        }
        Ok(())
    }

    fn trusted(&self) -> bool {
        self.host.scan().iter().any(|s| s.udid == self.udid && s.trusted == Some(true))
    }

    /// Why nothing may go to the phone now, as far as the phone says. Can take as long as reading a picture.
    pub(crate) fn refusal(&self) -> Option<Error> {
        if let Err(e) = self.is_open() {
            return Some(e);
        }
        if self.byhand.is_on() {
            return Some(crate::byhand::in_use());
        }
        self.trust_refusal()
    }

    /// Only iOS's own question. What the user opens by hand holds up an agent, and never the user themselves, who work the phone
    /// from the live page.
    pub(crate) fn trust_refusal(&self) -> Option<Error> {
        (self.cfg.trust_guard && self.trust_question()).then(|| error(self.trusted(), false))
    }

    /// The user or this program ended control.
    pub(crate) fn halted(&self) -> Option<Error> {
        let [paused, stopping, retired] = self.halt.get()?;
        if paused.load(Relaxed) {
            return Some(crate::paused());
        }
        (stopping.load(Relaxed) || retired.load(Relaxed)).then(|| Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC, so nothing more was sent. Don't go on unless the user asks for it"))
    }

    /// Hands that stay still while something speaks against it. A pause is asked for last: it can come while a picture is read, and
    /// what lets go of everything then is over before the input begins.
    pub(crate) fn careful(&self, h: Arc<dyn Hands>) -> Arc<dyn Hands> {
        let asks: Arc<dyn Fn() -> Option<Error> + Send + Sync> = match self.me.get() {
            Some(u) => {
                let u = u.clone();
                Arc::new(move || u.upgrade().and_then(|u| u.refusal().or_else(|| u.halted())))
            }
            None => Arc::new(|| None),
        };
        Arc::new(Careful { h, asks, pass: self.pass.clone() })
    }
}

impl Core {
    /// Looks for the Trust question before anything is sent to the phone or shown to the agent. `turn`: the caller has
    /// the phone to itself. Ok with what to tell when a question was cleared, an error while one is up.
    pub(crate) fn heed_question(&self, u: &Arc<Unit>, turn: bool, cancelled: &dyn Fn() -> bool) -> Result<Option<&'static str>> {
        if !(u.cfg.trust_guard || u.cfg.trust_reconnect) {
            return Ok(None);
        }
        u.look_at_start(cancelled)?;
        if !u.trust_question() {
            return Ok(None);
        }
        let renewed = {
            let _turn = if turn { None } else { u.try_turn() };
            // somebody is in the middle of a batch: that call will be told
            if !turn && _turn.is_none() { false } else { self.renew(u, cancelled)? }
        };
        if renewed && !u.trust_question() {
            return Ok(Some(CLEARED));
        }
        if u.cfg.trust_guard { Err(error(u.trusted(), renewed)) } else { Ok(None) }
    }

    /// Restarts capture cleanly, once per start, and looks again. False: this wasn't the time for it.
    fn renew(&self, u: &Arc<Unit>, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let cable = self.host.scan().iter().any(|s| s.udid == u.udid && s.cable && !s.wireless && s.mode == Some(UsbMode::Control));
        let busy = u.eyes.recording().is_some() || u.transfers.load(Relaxed) > 0;
        let due = {
            let a = lock(&u.asks);
            a.starting() && a.renewed.is_none_or(|t| t.elapsed() > AGAIN)
        };
        if !u.cfg.trust_reconnect || !cable || busy || !due {
            return Ok(false);
        }
        // an open question of our own or of Apple's software is a real one
        if !matches!(self.host.trusts_us(&u.udid), Ok(true)) {
            tracing::info!("trust: the question on the screen is left alone, as the phone doesn't take our pair record");
            return Ok(false);
        }
        lock(&u.asks).renewed = Some(Instant::now());
        tracing::warn!("trust: the phone takes our pair record and shows the Trust question all the same: renewing the USB connection, once");
        u.let_go();
        u.eyes.stop();
        let end = Instant::now() + BACK;
        loop {
            self.host.changed(Duration::from_millis(250));
            if matches!(self.host.trusts_us(&u.udid), Ok(true)) || Instant::now() >= end || cancelled() {
                break;
            }
        }
        // the question may come back with the capture, a moment after the first picture
        let mut last = u.picture(cancelled)?;
        let end = Instant::now() + GONE;
        loop {
            let _ = u.read(&last);
            if lock(&u.asks).now() == Some(Question::Trust) || Instant::now() >= end || cancelled() {
                break;
            }
            last = u.eyes.newer(last.id(), Duration::from_millis(300)).unwrap_or(last);
        }
        let there = lock(&u.asks).now() == Some(Question::Trust);
        tracing::warn!("trust: after renewing the USB connection the question is {}", if there { "still there" } else { "gone" });
        Ok(true)
    }
}

#[derive(Clone)]
struct Careful {
    h: Arc<dyn Hands>,
    /// Why nothing may be sent now, if there is a reason.
    asks: Arc<dyn Fn() -> Option<Error> + Send + Sync>,
    /// Open only for an input that was looked at.
    pass: Arc<Pass>,
}

impl Careful {
    fn may(&self) -> Result<&dyn Hands> {
        match (self.asks)() {
            Some(e) => Err(e),
            None => Ok(&*self.h),
        }
    }
}

impl Careful {
    fn finger(&self) -> Result<&dyn Hands> {
        self.pass.finger()?;
        self.may()
    }

    fn rest(&self) -> Result<&dyn Hands> {
        self.pass.any()?;
        self.may()
    }
}

/// Through the same checks as an agent's input, but for the one of the user's yes.
pub(crate) fn for_the_user(h: Arc<dyn Hands>, asks: Arc<dyn Fn() -> Option<Error> + Send + Sync>) -> Arc<dyn Hands> {
    Arc::new(Careful { h, asks, pass: Arc::new(Pass::of_the_user()) })
}

/// A question that comes up while the finger is down stops it; the way up stays open.
struct CarefulHold {
    h: Box<dyn Hold>,
    c: Careful,
}

#[rustfmt::skip]
impl Hold for CarefulHold {
    fn finger(&self) -> (f64, f64) { self.h.finger() }
    fn left(&self) -> Duration { self.h.left() }
    fn room(&self) -> (f64, f64) { self.h.room() }
    fn by(&mut self, dx_pt: f64, dy_pt: f64) -> Result<()> { self.c.may()?; self.h.by(dx_pt, dy_pt) }
    fn to(&mut self, p: Point) -> Result<()> { self.c.may()?; self.h.to(p) }
    fn content(&mut self, pt: f64) -> Result<()> { self.c.may()?; self.h.content(pt) }
    fn approach(&mut self, pt: f64) -> Result<bool> { self.c.may()?; self.h.approach(pt) }
    fn followed(&mut self, content_pt: f64) -> bool { self.h.followed(content_pt) }
    fn wait(&self, d: Duration) -> Result<()> { self.c.may()?; self.h.wait(d) }
    fn lift(self: Box<Self>) -> Result<()> { self.h.lift() }
    fn lift_still(self: Box<Self>) -> Result<()> { self.h.lift_still() }
    fn lift_lost(self: Box<Self>) -> Result<()> { self.h.lift_lost() }
    fn back(self: Box<Self>) -> Result<()> { self.h.back() }
}

#[deny(clippy::missing_trait_methods)]
#[rustfmt::skip]
impl Fingers for Careful {
    fn hold(&self, p: Point, grip: Grip) -> Result<Box<dyn Hold>> {
        Ok(Box::new(CarefulHold { h: self.finger()?.hold(p, grip)?, c: self.clone() }))
    }
    fn rows(&self, p: Point, row_pt: f64, rows: i32, most: u32) -> Result<i32> { self.rest()?.rows(p, row_pt, rows, most) }
    fn tap_then_drag(&self, p: Point, path: &[Point], hold: Duration, took: Duration) -> Result<()> { self.rest()?.tap_then_drag(p, path, hold, took) }
    fn carry(&self, p: Point, to: Point, most: Duration, rest: Duration, seen: &mut dyn FnMut() -> Result<Seen>) -> Result<Carried> {
        self.rest()?.carry(p, to, most, rest, &mut || self.may().and_then(|_| seen()))
    }
    fn touches(&self) -> bool { self.h.touches() }
    fn play(&self, way: &[Vec<Point>], every: Duration) -> Result<()> { self.rest()?.play(way, every) }
    fn characters(&self) -> Characters { self.h.characters() }
    fn try_unicode(&self, s: &str) -> Result<()> { self.pass.text(s)?; self.may()?.try_unicode(s) }
    fn unicode_works(&self, ios: &str, yes: bool) { self.h.unicode_works(ios, yes) }
    fn on_ios(&self, ios: &str) { self.h.on_ios(ios) }
}

#[rustfmt::skip]
impl phone::Live for Careful {
    fn live_to(&self, p: Point) -> Result<()> { self.finger()?.live_to(p) }
    // letting go is always open
    fn live_buttons(&self, p: Point, buttons: u8) -> Result<()> { if buttons == 0 { self.h.live_buttons(p, 0) } else { self.finger()?.live_buttons(p, buttons) } }
    fn live_wheel(&self, p: Point, dx: f64, dy: f64) -> Result<bool> { self.finger()?.live_wheel(p, dx, dy) }
    fn live_keys(&self, mods: u8, key: u8) -> Result<()> {
        if (mods, key) == (0, 0) {
            return self.h.live_keys(0, 0);
        }
        // any of them can send something
        self.pass.key("return")?;
        self.may()?.live_keys(mods, key)
    }
    // so is lifting all fingers
    fn live_fingers(&self, at: [Option<Point>; 3]) -> Result<()> { if at.iter().all(Option::is_none) { self.h.live_fingers(at) } else { self.finger()?.live_fingers(at) } }
    fn live_on(&self) { self.h.live_on() }
}

// a function left out here would run the trait's own rough version instead of the phone's, and nobody would notice
#[deny(clippy::missing_trait_methods)]
#[rustfmt::skip]
impl Hands for Careful {
    fn ready(&self) -> bool { self.h.ready() }
    fn set_rotation(&self, q: u8) { self.h.set_rotation(q) }
    fn point(&self, p: Point) -> Result<()> { self.may()?.point(p) }
    fn tap(&self, p: Point, count: u32) -> Result<()> { self.finger()?.tap(p, count) }
    fn press(&self, p: Point) -> Result<()> { self.finger()?.press(p) }
    fn release(&self) -> Result<()> { self.h.release() }
    fn long_press(&self, p: Point, hold: Duration) -> Result<()> { self.finger()?.long_press(p, hold) }
    fn drag(&self, path: &[Point], hold: Duration, took: Duration, rest: Duration) -> Result<()> { self.rest()?.drag(path, hold, took, rest) }
    fn scroll(&self, p: Point, dx: f64, dy: f64, fling: bool) -> Result<()> { self.rest()?.scroll(p, dx, dy, fling) }
    fn wheel(&self, p: Point, down: i32, right: i32) -> Result<()> { self.may()?.wheel(p, down, right) }
    fn roll(&self, p: Point, dx: f64, dy: f64) -> Result<()> { self.may()?.roll(p, dx, dy) }
    fn park(&self) -> Result<()> { self.may()?.park() }
    fn text(&self, s: &str) -> Result<()> { self.pass.text(s)?; self.may()?.text(s) }
    fn text_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<phone::Typing>) -> Result<()> { self.pass.text(s)?; self.may()?.text_watched(s, watch) }
    fn key(&self, chord: &str) -> Result<()> { self.pass.key(chord)?; self.may()?.key(chord) }
    fn home(&self) -> Result<()> { self.may()?.home() }
    fn spotlight(&self) -> Result<()> { self.may()?.spotlight() }
    fn app_switcher(&self) -> Result<()> { self.may()?.app_switcher() }
    fn system(&self, item: SystemMenu) -> Result<()> { self.may()?.system(item) }
    fn next_way(&self) -> bool { self.h.next_way() }
    fn gaps(&self) -> Vec<(Duration, Duration)> { self.h.gaps() }
    fn way(&self, what: &str) -> phone::Way { self.h.way(what) }
    fn forget_way(&self, what: &str) { self.h.forget_way(what) }
    fn keyboard(&self, mode: KeyboardMode) -> Result<()> { self.may()?.keyboard(mode) }
    fn release_all(&self) { self.h.release_all() }
    fn nudge(&self) -> Result<()> { self.may()?.nudge() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::Rect;

    const SIZES: [(f32, f32); 3] = [(750.0, 1334.0), (1179.0, 2556.0), (1284.0, 2778.0)];

    /// Text at fractions of the picture, by its centre.
    fn line(t: &str, x: f32, y: f32, (w, h): (f32, f32)) -> TextLine {
        let (lw, lh) = ((t.chars().count() as f32 * 0.022).min(0.7) * w, 0.018 * h);
        TextLine { text: t.into(), bounds: Rect::new(x * w - lw / 2.0, y * h - lh / 2.0, lw, lh), confidence: 0.9, words: Vec::new() }
    }

    fn dialog(header: &[&str], no: &str, yes: &str, s: (f32, f32)) -> Vec<TextLine> {
        let mut v = vec![line("9:41", 0.2, 0.03, s), line("Mail", 0.2, 0.3, s)];
        v.extend(header.iter().enumerate().map(|(i, t)| line(t, 0.5, 0.42 + 0.025 * i as f32, s)));
        v.extend([line("Some text that explains it", 0.5, 0.52, s), line(no, 0.32, 0.58, s), line(yes, 0.68, 0.58, s)]);
        v
    }

    /// Everything of a held finger that sends stops at the question, and it can still be lifted.
    #[test]
    fn a_held_finger_stops_at_the_question() {
        use std::sync::atomic::AtomicBool;
        let sim = testkit::Sim::new(testkit::Config::default());
        sim.take_characters(Characters::Taken);
        let up = Arc::new(AtomicBool::new(false));
        let asked = up.clone();
        let c = Careful { h: Arc::new(sim.clone()), asks: Arc::new(move || asked.load(Relaxed).then(|| Error::new(Code::Interrupted, "asks"))), pass: Arc::default() };
        let _open = c.pass.clone().open(crate::pass::Kind::Finger);
        let stopped = |r: Result<()>| assert_eq!(r.unwrap_err().code, Code::Interrupted);
        let mut h = c.hold((0.5, 0.5), Grip::card(phone::Axis::Down)).unwrap();
        h.by(0.0, 30.0).unwrap();
        up.store(true, Relaxed);
        let n = sim.inputs();
        stopped(h.by(0.0, 5.0));
        stopped(h.to((0.5, 0.6)));
        stopped(h.content(40.0));
        stopped(h.approach(40.0).map(drop));
        stopped(h.wait(Duration::ZERO));
        assert_eq!((sim.inputs(), h.finger()), (n, (0.0, 30.0)));
        h.lift().unwrap();
        assert!(!sim.held());
        stopped(c.hold((0.5, 0.5), Grip::wheel()).map(drop));
        stopped(c.rows((0.5, 0.5), 32.0, 1, 1).map(drop));
        stopped(c.tap_then_drag((0.5, 0.5), &[(0.5, 0.7)], Duration::ZERO, Duration::ZERO));
        stopped(c.try_unicode("a"));
        assert_eq!(sim.inputs(), n);
        // it comes up while something is picked up
        up.store(false, Relaxed);
        let r = c.carry((0.5, 0.5), (0.5, 0.7), Duration::from_secs(2), Duration::ZERO, &mut || {
            up.store(true, Relaxed);
            Ok(Seen::NotYet)
        });
        stopped(r.map(drop));
        assert!(!sim.held());
    }

    #[test]
    fn the_trust_question_in_every_language() {
        assert_eq!(WORDS.len(), 49);
        for s in SIZES {
            for (header, yes, no, code) in WORDS {
                assert_eq!(question(&dialog(&[header], no, yes, s), s), Some(Question::Trust), "{header}");
                // wrapped, and with the buttons read as one line
                let words: Vec<&str> = header.split(' ').collect();
                if words.len() > 1 {
                    let (a, b) = words.split_at(words.len() / 2);
                    let mut v = dialog(&[&a.join(" "), &b.join(" ")], "", "", s);
                    v.push(line(&format!("{no} {yes}"), 0.5, 0.58, s));
                    assert_eq!(question(&v, s), Some(Question::Trust), "{header}");
                }
                if !code.is_empty() {
                    assert_eq!(question(&[line(code, 0.5, 0.3, s)], s), Some(Question::Trust), "{code}");
                }
            }
            // small reading mistakes
            assert_eq!(question(&dialog(&["Trust Thls Computer ?"], "Don't Trust", "Trust", s), s), Some(Question::Trust));
        }
    }

    #[test]
    fn other_questions_are_no_trust_question() {
        for s in SIZES {
            assert_eq!(question(&dialog(&["Allow this device to access photos and videos?"], "Don't Allow", "Allow", s), s), Some(Question::Other));
            // a language nobody has words for here
            assert_eq!(question(&dialog(&["Zu ku di kompu?"], "Ne fidu", "Fidu", s), s), Some(Question::Other));
            for plain in [
                vec![],
                vec![line("Trust This Computer?", 0.5, 0.4, s)],
                vec![line("Settings", 0.5, 0.1, s), line("Wi-Fi", 0.2, 0.3, s), line("Wi-Fi Assist", 0.7, 0.3, s)],
                vec![line("Photos", 0.2, 0.5, s), line("Shared Photos", 0.5, 0.5, s), line("More Photos", 0.8, 0.5, s), line("Albums", 0.5, 0.45, s)],
                vec![line("How to answer when the phone asks whether to trust this computer or not", 0.5, 0.4, s), line("Trust", 0.5, 0.5, s)],
            ] {
                assert_ne!(question(&plain, s), Some(Question::Trust));
            }
            let list = [line("Wi-Fi", 0.2, 0.3, s), line("Wi-Fi Assist", 0.7, 0.3, s), line("Photos", 0.2, 0.5, s), line("Shared Photos", 0.5, 0.5, s), line("More Photos", 0.8, 0.5, s), line("Albums", 0.5, 0.45, s)];
            assert_eq!(question(&list, s), None);
        }
    }

    /// The best of many, so that a busy PC doesn't matter.
    #[test]
    #[cfg_attr(debug_assertions, ignore = "measures a release build")]
    fn a_full_screen_takes_next_to_no_time() {
        let s = SIZES[2];
        let texts = ["Notifications and more", "Wi-Fi", "Screen Time settings", "Privacy & Security", "Software Update is here"];
        let v: Vec<TextLine> = (0..60).map(|i| line(texts[i % 5], 0.3, 0.13 + i as f32 * 0.0122, s)).collect();
        let once = || {
            let t = Instant::now();
            assert_eq!(question(std::hint::black_box(&v), s), None);
            t.elapsed()
        };
        let best = (0..50).map(|_| once()).min().unwrap();
        println!("{best:?}");
        assert!(best < Duration::from_millis(5), "{best:?}");
    }
}
