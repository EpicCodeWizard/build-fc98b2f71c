//! Whole sessions with a scripted phone over loopback: real FairPlay handshakes (recorded), the
//! phone's side of the PIN, its keys, its framing and its clock.

use std::io::Write;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airplay::protocol::mirror::build;
use airplay::protocol::pin::client::Client as Pin;
use airplay::protocol::plistv::{self, dict, dict_binary};
use airplay::protocol::rtsp::{self, ParsedResponse, Request};
use airplay::protocol::{fairplay, keys, pairing, timing};
use airplay::{Config, Receiver, State, audio};
use capture::frame::{FR_IDR, FrameRecord};
use capture::ingest::{FrameSink, IngestSource, Link};
use plist::{Dictionary, Value};

#[path = "../../eyes/tests/common/mod.rs"]
mod common;

const URI: &str = "rtsp://127.0.0.1/1";

fn hex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
}

/// (message 2 of fp-setup, encrypted key, key)
fn fairplay_vectors() -> Vec<[Vec<u8>; 3]> {
    let text = include_str!("data/fairplay_vectors.txt");
    let line = |l: &str| l.split([' ', '|']).filter(|w| !w.is_empty()).map(hex).collect::<Vec<_>>().try_into().unwrap();
    text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(line).collect()
}

#[test]
fn recorded_keys_unwrap() {
    let all = fairplay_vectors();
    assert_eq!(all.len(), 20);
    for [message, ekey, key] in all {
        let mut p = fairplay::PlayFair::default();
        assert_eq!(p.setup(&message).unwrap()[12..], message[144..]);
        assert_eq!(p.decrypt_key(&ekey).unwrap()[..], key);
    }
}

#[test]
fn stream_keys_match_another_implementation() {
    for l in include_str!("data/stream_key_vectors.txt").lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let w: Vec<&str> = l.split(' ').collect();
        let (k, iv) = keys::stream_key_iv(&hex(w[0]).try_into().unwrap(), w[1].parse().unwrap());
        assert_eq!((k.to_vec(), iv.to_vec()), (hex(w[2]), hex(w[3])));
    }
}

struct Conn {
    s: TcpStream,
    buf: Vec<u8>,
    seq: u32,
}

impl Conn {
    fn new(at: SocketAddr) -> Conn {
        let s = TcpStream::connect(at).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        Conn { s, buf: Vec::new(), seq: 0 }
    }

    fn try_call(&mut self, method: &str, uri: &str, body: Vec<u8>) -> Option<ParsedResponse> {
        self.seq += 1;
        let r = Request { method: method.into(), uri: uri.into(), proto: "RTSP/1.0".into(), headers: vec![("CSeq".into(), self.seq.to_string())], body };
        self.s.write_all(&r.encode()).ok()?;
        rtsp::read_response(&mut self.s, &mut self.buf).ok()?
    }

    fn call(&mut self, method: &str, uri: &str, body: Vec<u8>) -> ParsedResponse {
        self.try_call(method, uri, body).expect("an answer")
    }

    fn plist(&mut self, method: &str, uri: &str, d: Dictionary) -> Result<Dictionary, u16> {
        let r = self.call(method, uri, dict_binary(d));
        if r.status == 200 { Ok(plistv::parse_dict(&r.body).unwrap_or_default()) } else { Err(r.status) }
    }
}

/// The scripted iPhone.
struct Phone {
    at: SocketAddr,
    id: pairing::client::Client,
    name: String,
}

struct Session {
    c: Conn,
    key: [u8; 16],
    /// Stops the phone's clock.
    over: Arc<AtomicBool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.over.store(true, SeqCst);
    }
}

impl Phone {
    fn new(r: &Receiver, name: &str) -> Phone {
        Phone { at: listening(r), id: Default::default(), name: name.into() }
    }

    /// As iOS does: asks for the PIN on a connection it closes, and types it in on another.
    fn pair(&self, r: &Receiver, type_in: impl Fn(&str) -> String) -> Result<(), u16> {
        let a = Conn::new(self.at).call("POST", "/pair-pin-start", vec![]);
        if a.status != 200 {
            return Err(a.status);
        }
        let State::Pin(pin) = r.status().state else { panic!("{:?}", r.status()) };
        assert!(r.status().user_action().unwrap().contains(&pin));
        let (mut c, mut p) = (Conn::new(self.at), Pin::new(&self.name));
        let a = c.plist("POST", "/pair-setup-pin", p.hello())?;
        let a = c.plist("POST", "/pair-setup-pin", p.proof(&a, &type_in(&pin)))?;
        let a = c.plist("POST", "/pair-setup-pin", p.key(&a, self.id.ed.verifying_key().to_bytes()))?;
        assert_eq!(p.done(&a), receiver_key(self.at));
        Ok(())
    }

    /// Up to and including the first SETUP. The error is the status that stopped it.
    fn connect(&mut self, pin: bool) -> Result<Session, u16> {
        let mut c = Conn::new(self.at);
        let mut secret = None;
        if pin {
            self.id = pairing::client::Client::with_key(self.id.ed.clone());
            let r = c.call("POST", "/pair-verify", self.id.verify1());
            if r.body.is_empty() {
                return Err(0); // iOS asks for a PIN now
            }
            let two = self.id.verify2(&receiver_key(self.at), &r.body).unwrap();
            assert_eq!(c.call("POST", "/pair-verify", two).status, 200);
            secret = self.id.secret;
        }
        let [message, ekey, key] = fairplay_vectors().swap_remove(1);
        let first = [&b"FPLY\x03\x01\x01\0\0\0\0\x04\x02\0"[..], &[message[12], 0xbb]].concat();
        assert_eq!(c.call("POST", "/fp-setup", first).body.len(), 142);
        assert_eq!(c.call("POST", "/fp-setup", message).body.len(), 32);
        let clock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let r = c.plist("SETUP", URI, first_setup(ekey, &self.name, clock.local_addr().unwrap().port()))?;
        assert!(r["timingPort"].as_unsigned_integer().unwrap() > 0);
        let over = Arc::new(AtomicBool::new(false));
        let o = over.clone();
        // its clock is 5 s ahead
        std::thread::spawn(move || while timing::answer_one(&clock, 5_000_000, &|| o.load(SeqCst)) {});
        Ok(Session { c, key: keys::session_key(&key.try_into().unwrap(), secret.as_ref()), over })
    }
}

fn first_setup(ekey: Vec<u8>, name: &str, clock: u16) -> Dictionary {
    dict(vec![
        ("ekey", Value::Data(ekey)),
        ("eiv", Value::Data(vec![3; 16])),
        ("timingPort", plistv::uint(clock.into())),
        ("timingProtocol", "NTP".into()),
        ("deviceID", name.into()),
        ("name", name.into()),
        ("model", "iPhone15,2".into()),
        ("osVersion", "26.4.2".into()),
        ("combinedGetInfoWithControlSetup", true.into()),
    ])
}

fn receiver_key(at: SocketAddr) -> [u8; 32] {
    let d = plistv::parse_dict(&Conn::new(at).call("GET", "/info", vec![]).body).unwrap();
    d["pk"].as_data().unwrap().try_into().unwrap()
}

struct Video {
    s: TcpStream,
    enc: build::Sender,
}

impl Session {
    fn video(&mut self, id: i64) -> Video {
        let st = dict(vec![("type", plistv::uint(110)), ("streamConnectionID", Value::Integer(id.into())), ("latencyMs", plistv::uint(90))]);
        let r = self.c.plist("SETUP", URI, dict(vec![("streams", Value::Array(vec![Value::Dictionary(st)]))])).unwrap();
        let port = r["streams"].as_array().unwrap()[0].as_dictionary().unwrap()["dataPort"].as_unsigned_integer().unwrap() as u16;
        let (k, iv) = keys::stream_key_iv(&self.key, id as u64);
        assert_eq!(self.c.call("RECORD", URI, vec![]).status, 200);
        Video { s: TcpStream::connect(("127.0.0.1", port)).unwrap(), enc: build::Sender::new(&k, &iv) }
    }

    fn teardown(&mut self, types: &[u64]) -> u16 {
        let s = types.iter().map(|t| Value::Dictionary(dict(vec![("type", plistv::uint(*t))]))).collect();
        self.c.call("TEARDOWN", URI, if types.is_empty() { vec![] } else { dict_binary(dict(vec![("streams", Value::Array(s))])) }).status
    }
}

impl Video {
    fn format(&mut self, w: f32, h: f32, off: bool) {
        let [sps, pps, _] = clip();
        let mut b = build::codec_packet(&build::avcc(&sps, &pps), false, w, h);
        if off {
            b[6] = 0x56;
        }
        self.s.write_all(&b).unwrap();
    }

    fn picture(&mut self, nal: &[u8]) {
        self.picture_of(nal, 0);
    }

    /// One that the phone took so long ago.
    fn picture_of(&mut self, nal: &[u8], ago_ms: i64) {
        let b = self.enc.video_packet(&build::length_prefixed(&[nal]), timing::us_to_ntp(timing::now_us() + 5_000_000 - ago_ms * 1000), nal[0] & 31 == 5);
        // in pieces, as they come over Wi-Fi
        b.chunks(100).for_each(|c| self.s.write_all(c).unwrap());
    }
}

/// SPS, PPS and one whole black picture.
fn clip() -> [Vec<u8>; 3] {
    let b = include_bytes!("data/black.h264");
    let mut out: [Vec<u8>; 3] = Default::default();
    let mut at = capture::nal::find_start_code(b, 0, b.len());
    while at < b.len() {
        let next = capture::nal::find_start_code(b, at + 3, b.len());
        let mut n = &b[at + 3..next];
        while let [rest @ .., 0] = n {
            n = rest;
        }
        match n[0] & 31 {
            7 => out[0] = n.into(),
            8 => out[1] = n.into(),
            5 => out[2] = n.into(),
            _ => {}
        }
        at = next;
    }
    assert!(out.iter().all(|n| !n.is_empty()));
    out
}

fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    nals.iter().flat_map(|n| [&[0, 0, 0, 1], *n].concat()).collect()
}

#[derive(Default)]
struct Seen {
    links: Vec<Result<(), String>>,
    params: Vec<Vec<u8>>,
    pictures: Vec<(Vec<u8>, FrameRecord)>,
    sound: Vec<u8>,
    size: (u32, u32),
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Seen>>);

impl FrameSink for Sink {
    fn on_link(&mut self, l: Link) {
        self.0.lock().unwrap().links.push(match l {
            Link::Up => Ok(()),
            Link::Down(e) => Err(e.into()),
        });
    }
    fn on_params(&mut self, b: &[u8]) {
        self.0.lock().unwrap().params.push(b.into());
    }
    fn on_picture(&mut self, b: &[u8], r: &mut FrameRecord) {
        self.0.lock().unwrap().pictures.push((b.into(), *r));
    }
    fn on_expected_size(&mut self, w: u32, h: u32) {
        self.0.lock().unwrap().size = (w, h);
    }
    fn on_audio(&mut self, b: &[u8]) {
        self.0.lock().unwrap().sound.extend(b);
    }
    fn on_audio_format(&mut self, f: &capture::valeria::packets::AudioFormat) {
        assert!(f.is_s16());
    }
}

impl Sink {
    fn has(&self, what: &str, f: impl Fn(&Seen) -> bool) {
        until(what, || f(&self.0.lock().unwrap()));
    }
}

/// A capture thread. Stops when dropped.
struct Reader(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

fn read(r: &Receiver) -> (Reader, Sink) {
    let (mut src, sink, stop) = (r.source(), Sink::default(), Arc::new(AtomicBool::new(false)));
    let (mut s, st) = (sink.clone(), stop.clone());
    let (ready, runs) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        src.open(&Default::default(), &mut s).unwrap();
        ready.send(()).unwrap();
        src.run(&st, &mut s).unwrap();
    });
    // a reader that comes late gets only what was sent since the last whole picture
    runs.recv().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    (Reader(stop, Some(t)), sink)
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
        self.1.take().unwrap().join().unwrap();
    }
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn start(pin: bool) -> Receiver {
    Receiver::start(Config { name: "Test PC".into(), pin, loopback: true, ..Config::default() }).unwrap()
}

fn listening(r: &Receiver) -> SocketAddr {
    until("listening", || !r.addresses().is_empty());
    r.addresses()[0]
}

fn state(r: &Receiver, want: fn(&State) -> bool) {
    until("the state", || want(&r.status().state));
}

#[test]
fn pair_mirror_and_come_back_without_a_pin() {
    let r = start(true);
    let mut p = Phone::new(&r, "A");
    assert_eq!(r.status().state, State::Waiting);
    assert!(r.status().user_action().unwrap().contains("Test PC"));
    assert_eq!(p.connect(true).err(), Some(0));
    p.pair(&r, |pin| pin.into()).unwrap();
    let mut s = p.connect(true).unwrap();
    assert_eq!(r.status().state, State::Connecting);
    let (reader, sink) = read(&r);
    let mut v = s.video(-6_917_529_027_641_081_856);
    let [sps, pps, whole] = clip();
    v.format(1284.0, 2778.0, false);
    v.picture(&whole);
    v.picture(&[0x41, 1, 2, 3]);
    sink.has("two pictures", |s| s.pictures.len() == 2);
    {
        let s = sink.0.lock().unwrap();
        assert_eq!((s.links.clone(), s.size), (vec![Ok(())], (1284, 2778)));
        assert_eq!(s.params, [annexb(&[&sps, &pps])]);
        assert_eq!(s.pictures[0].0, annexb(&[&whole]));
        assert!(s.pictures[0].1.flags & FR_IDR != 0 && s.pictures[1].1.flags & FR_IDR == 0);
        assert!(s.pictures[0].1.t_last_byte > 0);
        // and the decoder takes them as they are
        let mut d = capture::Decoder::new(capture::Codec::H264, Default::default()).unwrap();
        let f = d.decode(&[&s.params[0][..], &s.pictures[0].0].concat(), 0).unwrap().expect("a picture");
        assert!(f.planes().width > 0 && !f.corrupt());
    }
    let st = r.status();
    assert_eq!((st.state, st.pictures, st.whole_pictures, st.bad_pictures), (State::Live, 2, 1, 0));
    assert_eq!(st.phone.unwrap().model, "iPhone15,2");
    state(&r, |s| *s == State::Still);
    until("the delay is known", || {
        v.picture(&[0x41, 9]);
        r.status().delay_ms.is_some_and(|d| d < 1000.0)
    });
    assert_eq!(s.teardown(&[110, 96]), 200);
    assert_eq!(s.teardown(&[]), 200);
    state(&r, |s| *s == State::Waiting);
    sink.has("the end", |s| s.links.last().is_some_and(|l| l.is_err()));
    // the same reader goes on with the next session, and the phone's size is known now
    let mut s = p.connect(true).unwrap();
    let d = plistv::parse_dict(&s.c.call("GET", "/info", vec![]).body).unwrap();
    assert_eq!(d["displays"].as_array().unwrap()[0].as_dictionary().unwrap()["height"].as_unsigned_integer(), Some(2778));
    let mut v = s.video(7);
    v.format(1284.0, 2778.0, false);
    v.picture(&whole);
    sink.has("the next session", |s| s.links.last() == Some(&Ok(())) && s.pictures.last().unwrap().1.flags & FR_IDR != 0);
    drop(reader);
    r.stop();
    until("everything closed", || TcpStream::connect(p.at).is_err());
}

#[test]
fn wrong_pins_and_strangers() {
    let r = start(true);
    let (mut a, mut b) = (Phone::new(&r, "A"), Phone::new(&r, "B"));
    let wrong = |p: &str| format!("{:04}", (p.parse::<u32>().unwrap() + 1) % 10000);
    assert_eq!(a.pair(&r, wrong), Err(470));
    assert_eq!(r.status().state, State::Waiting, "the PIN is used up");
    a.pair(&r, |p| p.into()).unwrap();
    assert!(!r.status().open);
    // nobody else, and nothing without pairing
    assert_eq!(b.pair(&r, |p| p.into()), Err(453));
    assert_eq!(b.connect(true).err(), Some(0));
    assert_eq!(b.connect(false).err(), Some(401));
    for (m, u) in [("RECORD", URI), ("TEARDOWN", URI), ("POST", "/feedback"), ("SET_PARAMETER", URI), ("SETUP", URI)] {
        assert_eq!(Conn::new(a.at).call(m, u, dict_binary(Dictionary::new())).status, 401, "{m}");
    }
    let mut s = a.connect(true).unwrap();
    r.pair();
    assert_eq!(b.pair(&r, |p| p.into()), Err(453), "not in the middle of a session");
    s.teardown(&[]);
    state(&r, |s| *s == State::Waiting);
    b.pair(&r, |p| p.into()).unwrap();
    assert_eq!(a.connect(true).err(), Some(0), "one phone at a time");
    let _s = b.connect(true).unwrap();
    r.forget();
    state(&r, |s| *s == State::Waiting);
    assert_eq!(b.connect(true).err(), Some(0));
}

#[test]
fn a_reader_that_comes_late_starts_with_a_whole_picture() {
    let r = start(false);
    let mut p = Phone::new(&r, "A");
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    let whole = clip()[2].clone();
    v.format(500.0, 1080.0, false);
    v.picture(&whole);
    v.picture(&[0x41, 1]);
    until("drained", || r.status().pictures == 2);
    for n in 2..5 {
        let (reader, sink) = read(&r);
        sink.has("what came before", |s| s.pictures.len() == n && s.params.len() == 1);
        v.picture(&[0x41, n as u8]);
        sink.has("what comes now", |s| s.pictures.len() == n + 1);
        assert_eq!(sink.0.lock().unwrap().pictures[n].0, annexb(&[&[0x41, n as u8]]));
        assert!(sink.0.lock().unwrap().pictures[0].1.flags & FR_IDR != 0);
        drop(reader);
    }
    // a packet that doesn't decrypt breaks the chain: the next reader waits for a whole one
    v.s.write_all(&build::Sender::new(&[1; 16], &[1; 16]).video_packet(&[0xff; 64], 0, false)).unwrap();
    until("damage", || r.status().bad_pictures == 1);
    let (_reader, sink) = read(&r);
    sink.has("why there is nothing", |s| matches!(s.links.as_slice(), [Err(e)] if e.contains("off and on")));
}

#[test]
fn rotation_locking_and_dropping() {
    let r = start(false);
    let mut p = Phone::new(&r, "A");
    let (_reader, sink) = read(&r);
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    let whole = clip()[2].clone();
    v.format(500.0, 1080.0, false);
    v.picture(&whole);
    v.format(1080.0, 500.0, false);
    v.picture(&whole);
    sink.has("the turned picture", |s| s.pictures.len() == 2 && s.size == (1080, 500) && s.params.len() == 2);
    v.format(1080.0, 500.0, true);
    state(&r, |s| *s == State::Locked);
    sink.has("no picture", |s| s.links.last().unwrap().is_err());
    v.format(1080.0, 500.0, false);
    v.picture(&whole);
    state(&r, |s| *s == State::Live);
    sink.has("the picture again", |s| s.links.last() == Some(&Ok(())));
    // a lock: the display goes off, then the phone hangs up, on iOS 27 without naming the video
    v.format(1080.0, 500.0, true);
    state(&r, |s| *s == State::Locked);
    s.teardown(&[]);
    until("over", || s.c.try_call("POST", "/feedback", vec![]).is_none());
    assert_eq!(r.status().state, State::Locked);
    assert!(r.status().user_action().unwrap().starts_with("Unlock"));
    // out of range: the connection just ends
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(2);
    v.format(500.0, 1080.0, false);
    v.picture(&whole);
    state(&r, |s| *s == State::Live);
    drop((v, s));
    state(&r, |s| matches!(s, State::Lost(_)));
    // and the PC can end it too
    let mut s = p.connect(false).unwrap();
    r.hang_up();
    until("hung up", || s.c.try_call("POST", "/feedback", vec![]).is_none());
    // a phone that sends HEVC all the same
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(3);
    v.s.write_all(&build::codec_packet(&build::hvc1_entry(&[0x40, 1], &[0x42, 1], &[0x44, 1]), true, 1.0, 1.0)).unwrap();
    state(&r, |s| matches!(s, State::Lost(w) if w.contains("HEVC")));
}

#[test]
fn without_a_pin_the_same_phone_replaces_itself_and_others_wait() {
    let r = start(false);
    let (mut a, mut b) = (Phone::new(&r, "A"), Phone::new(&r, "B"));
    let mut first = a.connect(false).unwrap();
    assert_eq!(b.connect(false).err(), Some(453));
    let _second = a.connect(false).unwrap();
    until("the old session is over", || first.c.try_call("POST", "/feedback", vec![]).is_none());
    assert!(!r.status().open);
}

#[test]
fn sound_is_taken_decoded_and_handed_over() {
    let r = start(false);
    let mut p = Phone::new(&r, "A");
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    v.format(500.0, 1080.0, false);
    let setup = |s: &mut Session, ct: u64, spf: u64| {
        let st = dict(vec![("type", plistv::uint(96)), ("ct", plistv::uint(ct)), ("spf", plistv::uint(spf))]);
        let a = s.c.plist("SETUP", URI, dict(vec![("streams", Value::Array(vec![Value::Dictionary(st)]))])).unwrap();
        a["streams"].as_array().unwrap()[0].as_dictionary().unwrap()["dataPort"].as_unsigned_integer().unwrap() as u16
    };
    // one we can't read is taken all the same: iOS ends mirroring without it
    assert!(setup(&mut s, 99, 1) > 0);
    let port = setup(&mut s, 1, 352);
    let (_reader, sink) = read(&r);
    sink.has("a reader", |s| !s.links.is_empty());
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    for seq in 1..=3u8 {
        let mut b = [0x80, 0x60, 0, seq, 0, 0, 0, seq, 0, 0, 0, 0].to_vec();
        let mut pcm: Vec<u8> = (0..8).flat_map(|_| [0x12, seq]).collect();
        audio::encrypt(&s.key, &[3; 16], &mut pcm);
        b.extend(pcm);
        udp.send_to(&b, ("127.0.0.1", port)).unwrap();
    }
    let want: Vec<u8> = (1..=3u8).flat_map(|n| [n, 0x12].repeat(8)).collect();
    sink.has("the sound", |s| s.sound == want);
    assert_eq!(s.teardown(&[96]), 200);
    assert_eq!(s.c.call("POST", "/feedback", vec![]).status, 200, "the picture goes on");
}

#[test]
fn nonsense_is_survived() {
    let r = start(true);
    let p = Phone::new(&r, "A");
    let mut seed = 1u64;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for i in 0..60 {
        let mut c = Conn::new(p.at);
        let junk: Vec<u8> = (0..next() % 2000).map(|_| next() as u8).collect();
        if i % 2 == 0 {
            let _ = c.s.write_all(&junk);
        } else {
            let (m, u) = [("POST", "/pair-setup-pin"), ("POST", "/pair-verify"), ("POST", "/fp-setup"), ("SETUP", URI), ("POST", "/pair-setup"), ("GET", "/info")][next() % 6];
            assert!(c.try_call(m, u, junk).is_some());
        }
    }
    let c = Conn::new(p.at).call("GET", "/info", vec![]);
    assert_eq!(c.status, 200);
    // a flood is turned away, and it is over when they leave
    let many: Vec<Conn> = (0..20).map(|_| Conn::new(p.at)).collect();
    drop(many);
    until("room again", || Conn::new(p.at).try_call("GET", "/info", vec![]).is_some());
}

#[test]
fn the_pairing_outlives_the_receiver() {
    let file: PathBuf = std::env::temp_dir().join(format!("iphone-mcp-airplay-session-{}.bin", std::process::id()));
    let cfg = Config { loopback: true, file: Some(file.clone()), ..Config::default() };
    let r = Receiver::start(cfg.clone()).unwrap();
    let mut p = Phone::new(&r, "A");
    p.pair(&r, |p| p.into()).unwrap();
    let key = receiver_key(p.at);
    r.stop();
    let r = Receiver::start(cfg.clone()).unwrap();
    p.at = listening(&r);
    assert_eq!(receiver_key(p.at), key);
    assert!(!r.status().open && p.connect(true).is_ok());
    let id = r.status().phone.unwrap().id;
    r.stop();
    // forgotten while nothing runs, and only if it is the one
    airplay::forget_phone(Some(file.clone()), "another").unwrap();
    assert_eq!(airplay::Receiver::start(cfg.clone()).unwrap().status().phone.unwrap().id, id);
    airplay::forget_phone(Some(file.clone()), &id).unwrap();
    let r = Receiver::start(cfg).unwrap();
    assert!(r.status().phone.is_none() && r.status().open);
    r.stop();
    std::fs::remove_file(file).unwrap();
}

fn nals(b: &[u8]) -> Vec<&[u8]> {
    let (mut all, mut at) = (Vec::new(), 0);
    while at < b.len() {
        let next = capture::nal::find_start_code(b, at + 4, b.len());
        // the encoder writes 4-byte start codes
        let end = if next == b.len() { next } else { next - 1 };
        all.push(&b[at + 4..end]);
        at = end;
    }
    all
}

/// Somebody in between passes the phone's real login on, and then goes on by himself: all he doesn't have is the
/// secret of that login.
#[test]
fn a_login_that_was_passed_on_shows_nobody_elses_picture() {
    let r = start(true);
    let mut p = Phone::new(&r, "A");
    p.pair(&r, |p| p.into()).unwrap();
    for again in [true, false] {
        let mut s = p.connect(true).unwrap();
        if again {
            assert_ne!(s.c.call("POST", "/pair-verify", p.id.verify1()).status, 200, "the proof is made once");
        }
        let [_, ekey, key] = fairplay_vectors().swap_remove(1);
        let _ = s.c.plist("SETUP", URI, first_setup(ekey, "A", 9));
        s.key = key.try_into().unwrap();
        let mut v = s.video(5);
        v.format(500.0, 1080.0, false);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (0..8).for_each(|_| v.picture(&clip()[2]))));
        until("it is turned away", || matches!(r.status().state, State::Lost(_)) || r.status().pictures > 0);
        assert_eq!(r.status().pictures, 0, "his picture was taken for the phone's");
    }
}

/// The same key and the same number give the same keystream, so what the phone sent before could be sent again.
#[test]
fn a_stream_can_not_be_played_again() {
    let r = start(true);
    let mut p = Phone::new(&r, "A");
    p.pair(&r, |p| p.into()).unwrap();
    let mut s = p.connect(true).unwrap();
    let _v = s.video(1);
    let ask = |id: i64| {
        let st = dict(vec![("type", plistv::uint(110)), ("streamConnectionID", Value::Integer(id.into()))]);
        dict(vec![("streams", Value::Array(vec![Value::Dictionary(st)]))])
    };
    assert_eq!(s.c.plist("SETUP", URI, ask(1)).err(), Some(400));
    assert!(s.c.plist("SETUP", URI, ask(2)).is_ok());
}

/// Whose picture it is follows from the key of the pairing. What the phone says about itself can be written by anybody.
#[test]
fn a_phone_is_known_by_its_key_and_not_by_what_it_claims() {
    let r = start(true);
    let mut p = Phone::new(&r, "A");
    p.pair(&r, |p| p.into()).unwrap();
    let mut id = |name: &str| {
        p.name = name.into();
        let mut s = p.connect(true).unwrap();
        let id = r.status().phone.unwrap().id;
        s.teardown(&[]);
        state(&r, |s| *s == State::Waiting);
        id
    };
    let (a, b) = (id("A"), id("B"));
    assert!(a == b && a != "A" && !a.is_empty(), "{a} {b}");
}

/// A camera on a phone that mirrors, with one picture on it. The rest of `nals` builds on it.
fn camera(r: &Arc<Receiver>, p: &mut Phone, nals: &[&[u8]]) -> (eyes::Camera, Session, Video) {
    use phone::Eyes;
    let from = r.clone();
    let source = eyes::Source::Wireless(eyes::Wireless::new(move || Box::new(from.source())));
    let c = eyes::Camera::new(eyes::Config { source, ..Default::default() });
    c.wake().unwrap();
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    v.s.write_all(&build::codec_packet(&build::avcc(nals[0], nals[1]), false, common::W as f32, common::H as f32)).unwrap();
    v.picture(nals[2]);
    until("a picture", || c.latest().is_some());
    (c, s, v)
}

/// The rest of the connection goes on, as it has sockets of its own.
#[test]
fn a_video_connection_that_stalls_is_no_still_screen() {
    use phone::{Eyes, VideoState};
    let r = Arc::new(start(false));
    let mut p = Phone::new(&r, "A");
    let mut made = common::Stream::default();
    made.whole(90, 3).same(3);
    let nals = nals(&made.data);
    let (c, mut s, mut v) = camera(&r, &mut p, &nals);
    // still: the phone says so once a second
    let mut beat = |v: &mut Video, every: u64, n: u32, look: &dyn Fn()| {
        for _ in 0..n {
            std::thread::sleep(Duration::from_millis(every));
            v.s.write_all(&build::Sender::heartbeat()).unwrap();
            assert_eq!(s.c.call("POST", "/feedback", vec![]).status, 200);
            look();
        }
    };
    beat(&mut v, 1000, 4, &|| assert!(c.latest().is_some() && c.state() == VideoState::Live && r.status().state == State::Still));
    let first = c.latest().unwrap().id();
    // silence, but only here
    until("the stall is noticed", || c.latest().is_none());
    assert_eq!(c.state(), VideoState::Lost);
    assert!(!matches!(r.status().state, State::Live | State::Still));
    // what was on its way comes, all at once: none of it is the screen of now
    let t = Instant::now();
    v.picture_of(nals[3], 2500);
    v.s.write_all(&build::Sender::heartbeat()).unwrap();
    v.picture_of(nals[4], 1500);
    while t.elapsed() < Duration::from_millis(400) {
        assert!(c.latest().is_none());
        std::thread::sleep(Duration::from_millis(5));
    }
    // in step again on a still screen, and the picture is as old as it is
    beat(&mut v, 800, 3, &|| ());
    until("the picture is current again", || c.latest().is_some());
    let f = c.latest().unwrap();
    assert!(f.id() > first && f.at().elapsed() > t.elapsed() + Duration::from_millis(1300), "{:?}", f.at().elapsed());
    // or at once by a picture of now
    until("the next stall", || c.latest().is_none());
    v.picture(nals[5]);
    until("a new picture", || c.latest().is_some_and(|n| n.id() > f.id()));
}

/// The old stream is still in the reader's hands when the new one is offered.
#[test]
fn a_phone_that_comes_back_at_once_keeps_its_new_stream() {
    // when this fails, threads may hang, and the test has to end all the same
    let r: &'static Receiver = Box::leak(Box::new(start(false)));
    let mut p = Phone::new(r, "A");
    let (_reader, sink) = read(r);
    let whole = clip()[2].clone();
    let mut old = Vec::new();
    for n in 1..=20 {
        let mut s = p.connect(false).unwrap();
        let mut v = s.video(n);
        v.format(500.0, 1080.0, false);
        v.picture(&whole);
        sink.has("its picture", |s| s.pictures.len() as i64 == n);
        old.push((s, v));
    }
    r.hang_up();
    until("all of it is over", || !matches!(r.status().state, State::Live | State::Still | State::Connecting));
}

#[test]
fn it_closes_when_nobody_mirrors() {
    let idle = Duration::from_millis(1500);
    let r = Receiver::start(Config { name: "Test PC".into(), pin: false, loopback: true, idle, ..Config::default() }).unwrap();
    let mut p = Phone::new(&r, "A");
    let mut s = p.connect(false).unwrap();
    // not in the middle of a session, however still it is
    let t = Instant::now();
    while t.elapsed() < idle * 2 {
        assert_eq!(s.c.call("POST", "/feedback", vec![]).status, 200);
        std::thread::sleep(Duration::from_millis(200));
    }
    s.teardown(&[]);
    state(&r, |s| *s == State::Waiting);
    let t = Instant::now();
    state(&r, |s| *s == State::Off);
    assert!(t.elapsed() > idle / 2);
    until("every port is closed", || TcpStream::connect(p.at).is_err());
}

/// Neighbours that connect and say nothing.
#[test]
fn strangers_can_not_take_every_place() {
    let r = start(true);
    let mut p = Phone::new(&r, "A");
    p.pair(&r, |p| p.into()).unwrap();
    let at = p.at;
    let from = |last: u8| {
        let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        s.bind(&SocketAddr::from(([127, 0, 0, last], 0)).into()).unwrap();
        s.connect(&at.into()).unwrap();
        s
    };
    let _held: Vec<_> = (2..5).flat_map(|h| [h; 6]).map(from).collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut s = p.connect(true).unwrap();
    // and none of them ends the session
    let _more: Vec<_> = (5..9).flat_map(|h| [h; 6]).map(from).collect();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.c.call("POST", "/feedback", vec![]).status, 200);
}

/// Through `eyes`: shown, and recorded although the last whole picture is long ago.
#[test]
fn a_camera_shows_and_records_it() {
    use phone::{Eyes, Order, Recorder, VideoState};
    let r = Arc::new(start(false));
    let mut p = Phone::new(&r, "A");
    let from = r.clone();
    let source = eyes::Source::Wireless(eyes::Wireless::new(move || Box::new(from.source())));
    let c = eyes::Camera::new(eyes::Config { source, warm_for: Duration::from_millis(100), ..Default::default() });
    c.wake().unwrap();
    assert_eq!(c.state(), VideoState::Starting);
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    let mut made = common::Stream::default();
    made.whole(90, 3).same(900);
    let nals = nals(&made.data);
    v.s.write_all(&build::codec_packet(&build::avcc(nals[0], nals[1]), false, common::W as f32, common::H as f32)).unwrap();
    for n in &nals[2..] {
        v.picture(n);
    }
    until("all of it", || r.status().pictures == 901 && c.latest().is_some());
    assert_eq!(c.state(), VideoState::Live);
    let f = c.latest().unwrap();
    assert_eq!((f.planes().width as usize, f.planes().height as usize), (common::W, common::H));
    assert!(f.thumb().0[0] > 200 && f.thumb().0[common::W / 8 * 20] == 90);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(c.state(), VideoState::Live, "never stopped for being idle");
    let file = std::env::temp_dir().join(format!("iphone-mcp-airplay-{}.mp4", std::process::id()));
    c.record(&file, Order { audio: true, ..Order::default() }).unwrap();
    v.picture(nals.last().unwrap());
    std::thread::sleep(Duration::from_millis(200));
    let seconds = c.record_end().unwrap().seconds;
    assert!(seconds > 0.1);
    assert!(std::fs::metadata(&file).unwrap().len() > 1000);
    std::fs::remove_file(file).unwrap();
}

/// How long a picture takes from the phone's write to the sink, without a network.
/// `cargo test -p airplay --profile spike --test session -- --ignored --nocapture delay`
#[test]
#[ignore]
fn delay_over_loopback() {
    let r = start(false);
    let mut p = Phone::new(&r, "A");
    let mut s = p.connect(false).unwrap();
    let mut v = s.video(1);
    v.format(1284.0, 2778.0, false);
    v.picture(&clip()[2]);
    let (_reader, sink) = read(&r);
    sink.has("the first", |s| s.pictures.len() == 1);
    for size in [20_000, 60_000, 400_000] {
        let nal: Vec<u8> = std::iter::once(0x41).chain((0..size).map(|i| i as u8 | 1)).collect();
        let mut us = Vec::new();
        for _ in 0..300 {
            let b = v.enc.video_packet(&build::length_prefixed(&[&nal]), 0, false);
            let n = sink.0.lock().unwrap().pictures.len();
            let t = Instant::now();
            v.s.write_all(&b).unwrap();
            while sink.0.lock().unwrap().pictures.len() == n {
                std::hint::spin_loop();
            }
            us.push(t.elapsed().as_micros());
            std::thread::sleep(Duration::from_millis(3));
        }
        us.sort();
        println!("{size} bytes: p50 {} us, p95 {} us", us[150], us[285]);
    }
}
