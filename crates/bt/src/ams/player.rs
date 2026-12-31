//! The phone's player without any Bluetooth: what it said last, and one wish at a time.
//!
//! Music must never start by accident. So
//! - `play` is sent only for a wish to play that the user confirmed, and only to a player that is there and says it is
//!   paused. There is no command that toggles.
//! - skipping while paused starts some players: it needs the same yes.
//! - each command is sent once. Play the phone said afterwards decides whether it worked, and nobody knowing is an
//!   answer of its own. A wish ends with its connection and is never sent again on the next one.

use std::time::{Duration, Instant};

use phone::{Play, PlayOutcome, PlayState, Played, Playing};
use proto::{Code, Error, Result};

use super::wire::{self, Command, Playback, Update};

/// How long the player may take to say that it did it. A guess.
const PROOF: Duration = Duration::from_secs(3);
/// The same for one step of the volume.
const STEP: Duration = Duration::from_secs(2);
/// How long the phone may take to say what is played.
const TOLD: Duration = Duration::from_secs(1);
/// More steps than any volume has.
const STEPS: u32 = 40;
/// Louder than this only with the user's yes.
const LOUD: f32 = 0.5;
const NEAR: f32 = 0.005;

#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    pub what: Play,
    /// Only if this app is the player, by its name on the phone.
    pub app: Option<String>,
    /// The user said yes to it.
    pub confirm: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Put {
    Command(Command),
    /// To Entity Update.
    Watch(&'static [u8]),
}

#[derive(Debug, Default)]
pub struct Step {
    pub write: Vec<Put>,
    /// The end of the wish with this ticket.
    pub ended: Option<(u64, Result<PlayOutcome>)>,
    /// The answers to [`Player::look`].
    pub looks: Vec<(u64, Playing)>,
    /// This value came cut off: read it whole.
    pub whole: Option<(u8, u8)>,
}

struct Pending {
    ticket: u64,
    wish: Wish,
    before: Before,
    end: Instant,
    /// Volume: how much one step was, the volume before the step under way, and how many there were.
    step: Option<f32>,
    from: f32,
    steps: u32,
}

struct Before {
    state: Option<PlayState>,
    position: Option<f32>,
    index: Option<String>,
    track: [String; 4],
}

#[derive(Default)]
pub struct Player {
    name: Option<String>,
    playback: Option<(Playback, Instant)>,
    volume: Option<f32>,
    index: Option<String>,
    track: [String; 4],
    told: [bool; 4],
    watches_track: bool,
    /// None: the phone didn't say what the player can do.
    can: Option<Vec<u8>>,
    pending: Option<Pending>,
    looks: Vec<(u64, Instant)>,
}

impl Player {
    /// Play to write right after subscribing.
    pub fn start(&self) -> Vec<Put> {
        vec![Put::Watch(wire::WATCH_PLAYER), Put::Watch(wire::WATCH_QUEUE)]
    }

    fn state(&self) -> Option<PlayState> {
        self.playback.map(|p| p.0.state)
    }

    fn position(&self, now: Instant) -> Option<f32> {
        let (p, at) = self.playback?;
        let gone = if p.state == PlayState::Paused { 0.0 } else { now.saturating_duration_since(at).as_secs_f32() * p.rate };
        let end = wire::duration(&self.track[wire::DURATION as usize]).unwrap_or(f32::MAX);
        Some((p.elapsed + gone).clamp(0.0, end))
    }

    fn playing(&self, now: Instant) -> Playing {
        let s = |i: u8| self.track[i as usize].clone();
        Playing {
            player: self.name.clone(),
            state: self.state(),
            volume: self.volume,
            title: s(wire::TITLE),
            artist: s(wire::ARTIST),
            album: s(wire::ALBUM),
            position: self.position(now),
            duration: wire::duration(&self.track[wire::DURATION as usize]),
        }
    }

    /// Play is played. The first time the phone has to be asked for it.
    pub fn look(&mut self, ticket: u64, now: Instant) -> Step {
        self.looks.push((ticket, now + TOLD));
        let mut s = Step::default();
        if !std::mem::replace(&mut self.watches_track, true) {
            s.write.push(Put::Watch(wire::WATCH_TRACK));
        }
        self.answer(&mut s, now);
        s
    }

    fn answer(&mut self, s: &mut Step, now: Instant) {
        let all = self.told.iter().all(|t| *t) || self.name.is_none() && self.playback.is_none() && self.volume.is_some();
        let (due, rest) = std::mem::take(&mut self.looks).into_iter().partition(|l| all || l.1 <= now);
        self.looks = rest;
        let due: Vec<_> = due;
        s.looks.extend(due.into_iter().map(|(t, _)| (t, self.playing(now))));
    }

    /// The commands the player takes now.
    pub fn supported(&mut self, b: &[u8]) {
        self.can = Some(b.to_vec());
    }

    pub fn update(&mut self, b: &[u8], now: Instant) -> Step {
        let mut s = Step::default();
        let Some(u) = Update::parse(b) else { return s };
        if u.cut {
            s.whole = Some((u.entity, u.attribute));
        }
        let had = self.volume;
        match (u.entity, u.attribute) {
            (wire::PLAYER, wire::PLAYER_NAME) => {
                self.name = Some(u.value).filter(|n| !n.trim().is_empty());
                if self.name.is_none() {
                    self.playback = None;
                }
            }
            (wire::PLAYER, wire::PLAYER_STATE) => self.playback = wire::playback(&u.value).map(|p| (p, now)),
            (wire::PLAYER, wire::PLAYER_VOLUME) => self.volume = wire::volume(&u.value),
            (wire::QUEUE, wire::QUEUE_INDEX) => self.index = Some(u.value).filter(|v| !v.is_empty()),
            (wire::TRACK, a) if (a as usize) < self.track.len() => {
                self.track[a as usize] = u.value;
                self.told[a as usize] = !u.cut;
            }
            _ => return s,
        }
        self.answer(&mut s, now);
        self.progress(&mut s, had != self.volume, now);
        s
    }

    /// The whole of a value that came cut off, unless another one came meanwhile. None: it could not be read.
    pub fn whole(&mut self, entity: u8, attribute: u8, b: Option<&[u8]>, now: Instant) -> Step {
        let v = String::from_utf8_lossy(b.unwrap_or_default()).into_owned();
        let old = match (entity, attribute) {
            (wire::PLAYER, wire::PLAYER_NAME) => self.name.as_mut(),
            (wire::TRACK, a) => self.track.get_mut(a as usize),
            _ => None,
        };
        if let Some(old) = old.filter(|o| v.starts_with(o.as_str())) {
            *old = v;
        }
        if let (wire::TRACK, Some(t)) = (entity, self.told.get_mut(attribute as usize)) {
            *t = true;
        }
        let mut s = Step::default();
        self.answer(&mut s, now);
        s
    }

    /// Whoever wished for it doesn't want it any more. Play was sent stays sent.
    pub fn stop(&mut self) -> Step {
        let mut s = Step::default();
        self.end(&mut s, Played::NotConfirmed);
        s
    }

    pub fn wish(&mut self, ticket: u64, wish: Wish, now: Instant) -> Step {
        let mut s = Step::default();
        match self.judge(&wish) {
            Err(e) => s.ended = Some((ticket, Err(e))),
            Ok(None) => s.ended = Some((ticket, Ok(self.outcome(Played::Already, false)))),
            Ok(Some(c)) => {
                s.write.push(Put::Command(c));
                let before = Before { state: self.state(), position: self.position(now), index: self.index.clone(), track: self.track.clone() };
                let volume = matches!(wish.what, Play::Volume(_));
                let end = now + if volume { STEP } else { PROOF };
                self.pending = Some(Pending { ticket, wish, before, end, step: None, from: self.volume.unwrap_or(0.0), steps: 1 });
            }
        }
        s
    }

    /// The command to send first. None: it is so already.
    fn judge(&self, w: &Wish) -> Result<Option<Command>> {
        let no = |m: String| Err(Error { retryable: false, ..Error::new(Code::DeviceError, m) });
        let yes = |m: &str| if w.confirm { Ok(()) } else { Err(Error::new(Code::NotPermitted, format!("{m}: ask the user first, then call again with `confirm: true`"))) };
        if self.pending.is_some() {
            return Err(Error::new(Code::PhoneBusy, "The player still works on the last wish"));
        }
        if let Play::Volume(to) = w.what {
            if !(0.0..=1.0).contains(&to) {
                return Err(Error::new(Code::BadRequest, "The volume goes from 0 to 1"));
            }
            let Some(v) = self.volume else { return no("The phone doesn't say how loud it is, so nothing was sent".into()) };
            if (v - to).abs() <= NEAR {
                return Ok(None);
            }
            if to > v && to > LOUD {
                yes("That is loud")?;
            }
            return self.able(if to > v { Command::VolumeUp } else { Command::VolumeDown });
        }
        let Some(name) = &self.name else { return no("There is no player on the phone, so nothing was sent. To start something, open the app and tap it".into()) };
        if let Some(app) = w.app.as_ref().filter(|a| a.trim().to_lowercase() != name.to_lowercase()) {
            return no(format!("The player is '{name}', not '{}', so nothing was sent", app.trim()));
        }
        let Some(state) = self.state() else {
            return no(format!("'{name}' doesn't say whether it plays, so nothing was sent. Look at the screen"));
        };
        match (w.what, state) {
            (Play::Play, PlayState::Playing) | (Play::Pause, PlayState::Paused) => Ok(None),
            (Play::Play, PlayState::Paused) => {
                yes(&format!("This makes '{name}' play"))?;
                self.able(Command::Play)
            }
            (Play::Pause, _) => self.able(Command::Pause),
            (_, PlayState::Winding) => no(format!("'{name}' is winding, so nothing was sent")),
            (Play::Volume(_), _) => unreachable!("done above"),
            (skip, _) => {
                if state == PlayState::Paused {
                    yes(&format!("'{name}' is paused, and skipping can make it play"))?;
                }
                self.able(if skip == Play::Next { Command::Next } else { Command::Previous })
            }
        }
    }

    fn able(&self, c: Command) -> Result<Option<Command>> {
        if self.can.as_ref().is_some_and(|can| !can.contains(&(c as u8))) {
            return Err(Error { retryable: false, ..Error::new(Code::DeviceError, "The player doesn't take that now, so nothing was sent") });
        }
        Ok(Some(c))
    }

    fn outcome(&self, done: Played, started: bool) -> PlayOutcome {
        PlayOutcome { done, player: self.name.clone(), state: self.state(), volume: self.volume, started }
    }

    fn end(&mut self, s: &mut Step, done: Played) {
        let Some(p) = self.pending.take() else { return };
        let started = p.wish.what != Play::Play && p.before.state == Some(PlayState::Paused) && self.state() == Some(PlayState::Playing);
        s.ended = Some((p.ticket, Ok(self.outcome(done, started))));
    }

    /// Looks whether what the phone says now ends the wish, or calls for one more step of the volume.
    fn progress(&mut self, s: &mut Step, louder: bool, now: Instant) {
        let Some(p) = &self.pending else { return };
        let b = &p.before;
        let done = match p.wish.what {
            Play::Play => self.state() == Some(PlayState::Playing),
            Play::Pause => self.state() == Some(PlayState::Paused),
            // back to the start of the same one counts: that is what `previous` often does
            Play::Next | Play::Previous => {
                self.index != b.index && b.index.is_some() && self.index.is_some()
                    || self.track[..3] != b.track[..3] && b.track[..3].iter().any(|t| !t.is_empty())
                    || matches!((self.playback, b.position), (Some((p, _)), Some(old)) if p.elapsed + 1.5 < old)
            }
            Play::Volume(to) => {
                if louder {
                    self.turn(to, s, now);
                }
                return;
            }
        };
        if done {
            self.end(s, Played::Yes);
        }
    }

    fn turn(&mut self, to: f32, s: &mut Step, now: Instant) {
        let (Some(v), Some(p)) = (self.volume, &mut self.pending) else { return self.end(s, Played::NotConfirmed) };
        let moved = (v - p.from).abs();
        if moved > f32::EPSILON {
            p.step = Some(moved);
        }
        // never louder than asked
        let next = if v > to + NEAR {
            Command::VolumeDown
        } else if v < to - NEAR && p.step.is_none_or(|d| v + d <= to + NEAR) {
            Command::VolumeUp
        } else {
            return self.end(s, Played::Yes);
        };
        if p.steps == STEPS {
            return self.end(s, Played::NotConfirmed);
        }
        (p.from, p.end) = (v, now + STEP);
        p.steps += 1;
        s.write.push(Put::Command(next));
    }

    /// The phone refused the command, which it then didn't pass on. Not for one that got no answer.
    pub fn refused(&mut self, why: &str) -> Step {
        let mut s = Step::default();
        if self.pending.as_ref().is_some_and(|p| p.steps > 1) {
            self.end(&mut s, Played::NotConfirmed);
        } else if let Some(p) = self.pending.take() {
            s.ended = Some((p.ticket, Err(Error { retryable: false, ..Error::new(Code::DeviceError, format!("The phone refused it: {why}")) })));
        }
        s
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.iter().map(|p| p.end).chain(self.looks.iter().map(|l| l.1)).min()
    }

    pub fn tick(&mut self, now: Instant) -> Step {
        let mut s = Step::default();
        self.answer(&mut s, now);
        if self.pending.as_ref().is_some_and(|p| p.end <= now) {
            self.end(&mut s, Played::NotConfirmed);
        }
        s
    }

    /// The connection ended: whatever was sent, nobody will tell.
    pub fn lost(mut self) -> Step {
        let mut s = Step::default();
        (self.name, self.playback, self.volume) = (None, None, None);
        self.end(&mut s, Played::NotConfirmed);
        s.looks = std::mem::take(&mut self.looks).into_iter().map(|(t, _)| (t, Playing::default())).collect();
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(entity: u8, attribute: u8, v: &str) -> Vec<u8> {
        [&[entity, attribute, 0], v.as_bytes()].concat()
    }

    /// `state` as the phone writes it.
    fn player(state: &str) -> (Player, Instant) {
        let (mut p, t) = (Player::default(), Instant::now());
        p.update(&up(0, 0, "Tunes"), t);
        p.update(&up(0, 1, state), t);
        p.update(&up(0, 2, "0.5"), t);
        p.update(&up(1, 0, "3"), t);
        (p, t)
    }

    fn wish(what: Play) -> Wish {
        Wish { what, app: None, confirm: false }
    }

    fn sure(what: Play) -> Wish {
        Wish { confirm: true, ..wish(what) }
    }

    fn sent(s: &Step) -> Vec<Command> {
        s.write.iter().filter_map(|p| if let Put::Command(c) = p { Some(*c) } else { None }).collect()
    }

    fn end(s: Step) -> PlayOutcome {
        s.ended.expect("over").1.expect("no error")
    }

    fn error(s: Step) -> Error {
        assert!(s.write.is_empty(), "nothing is sent with an error");
        s.ended.expect("over").1.expect_err("an error")
    }

    const PAUSED: &str = "0,0,50";
    const PLAYING: &str = "1,1.0,50";

    #[test]
    fn play_needs_a_yes_a_player_and_a_known_state() {
        let (mut p, t) = player(PAUSED);
        assert_eq!(error(p.wish(1, wish(Play::Play), t)).code, Code::NotPermitted);
        let s = p.wish(2, sure(Play::Play), t);
        assert_eq!(sent(&s), [Command::Play]);
        assert!(s.ended.is_none(), "sent is not done");
        let o = end(p.update(&up(0, 1, PLAYING), t));
        assert_eq!((o.done, o.state, o.started), (Played::Yes, Some(PlayState::Playing), false));

        let (mut p, t) = (Player::default(), Instant::now());
        assert!(error(p.wish(1, sure(Play::Play), t)).detail.contains("no player"));
        p.update(&up(0, 1, PAUSED), t);
        assert!(error(p.wish(1, sure(Play::Play), t)).detail.contains("no player"), "a state alone is no player");
        p.update(&up(0, 0, "Tunes"), t);
        for odd in ["", "0,1.0,3", "7,0,0"] {
            p.update(&up(0, 1, odd), t);
            assert!(error(p.wish(1, sure(Play::Play), t)).detail.contains("doesn't say"), "{odd}");
        }
        p.update(&up(0, 1, "2,-8,3"), t);
        assert!(error(p.wish(1, sure(Play::Play), t)).detail.contains("winding"));
        p.update(&up(0, 0, ""), t);
        assert!(error(p.wish(1, sure(Play::Play), t)).detail.contains("no player"));
    }

    #[test]
    fn what_is_so_already_sends_nothing() {
        let (mut p, t) = player(PLAYING);
        let s = p.wish(1, wish(Play::Play), t);
        assert!(s.write.is_empty());
        assert_eq!(end(s).done, Played::Already);
        let (mut p, t) = player(PAUSED);
        let s = p.wish(1, wish(Play::Pause), t);
        assert!(s.write.is_empty());
        assert_eq!(end(s).done, Played::Already);
    }

    #[test]
    fn no_answer_is_not_done_and_not_repeated() {
        let (mut p, t) = player(PLAYING);
        assert_eq!(sent(&p.wish(1, wish(Play::Pause), t)), [Command::Pause]);
        assert_eq!(p.deadline(), Some(t + PROOF));
        assert!(p.tick(t + PROOF / 2).ended.is_none());
        let s = p.tick(t + PROOF);
        assert!(s.write.is_empty());
        assert_eq!(end(s).done, Played::NotConfirmed);
        assert!(p.update(&up(0, 1, PAUSED), t + PROOF).ended.is_none(), "too late");
        assert_eq!(p.deadline(), None);
    }

    #[test]
    fn a_wish_ends_with_its_connection() {
        let (mut p, t) = player(PAUSED);
        p.wish(4, sure(Play::Play), t);
        let s = p.lost();
        assert!(s.write.is_empty());
        assert!(matches!(&s.ended, Some((4, Ok(o))) if o.done == Played::NotConfirmed && o.state.is_none()));
        assert_eq!(Player::default().start(), [Put::Watch(wire::WATCH_PLAYER), Put::Watch(wire::WATCH_QUEUE)], "a new one starts without a command");
    }

    #[test]
    fn skipping_while_paused_needs_a_yes_and_says_when_it_started_music() {
        let (mut p, t) = player(PAUSED);
        for w in [Play::Next, Play::Previous] {
            assert_eq!(error(p.wish(1, wish(w), t)).code, Code::NotPermitted);
        }
        p.wish(1, sure(Play::Next), t);
        assert!(p.update(&up(0, 1, "1,1.0,60"), t).ended.is_none(), "playing alone is no proof");
        let o = end(p.update(&up(1, 0, "4"), t));
        assert_eq!((o.done, o.started), (Played::Yes, true));
    }

    #[test]
    fn skipping_is_proven_by_the_track_or_its_start() {
        let (mut p, t) = player(PLAYING);
        assert_eq!(sent(&p.wish(1, wish(Play::Next), t)), [Command::Next]);
        assert!(p.update(&up(0, 1, "1,1.0,50.2"), t).ended.is_none(), "goes on as before");
        assert_eq!(end(p.update(&up(1, 0, "4"), t)).done, Played::Yes);
        assert_eq!(sent(&p.wish(2, wish(Play::Previous), t)), [Command::Previous]);
        assert_eq!(end(p.update(&up(0, 1, "1,1.0,0"), t)).done, Played::Yes);
        assert_eq!(error({ p.wish(3, wish(Play::Next), t); p.wish(4, wish(Play::Next), t) }).code, Code::PhoneBusy);
    }

    #[test]
    fn only_the_named_player() {
        let (mut p, t) = player(PLAYING);
        let of = |a: &str| Wish { app: Some(a.into()), ..wish(Play::Pause) };
        assert!(error(p.wish(1, of("Radio"), t)).detail.contains("'Tunes', not 'Radio'"));
        assert_eq!(sent(&p.wish(1, of(" tunes"), t)), [Command::Pause]);
    }

    #[test]
    fn what_the_player_does_not_take_is_not_sent() {
        let (mut p, t) = player(PLAYING);
        p.supported(&[0, 1]);
        assert!(error(p.wish(1, wish(Play::Next), t)).detail.contains("doesn't take"));
        assert_eq!(sent(&p.wish(1, wish(Play::Pause), t)), [Command::Pause]);
        assert!(p.refused("0xA1").ended.unwrap().1.is_err());
    }

    /// A phone that turns the volume by `step`. The volume in the end, the loudest, and the commands.
    fn turn(from: f32, to: f32, step: f32) -> (PlayOutcome, f32, u32) {
        let (mut p, t) = player(PLAYING);
        p.update(&up(0, 2, &from.to_string()), t);
        let (mut v, mut top, mut n) = (from, from, 0);
        let mut s = p.wish(1, sure(Play::Volume(to)), t);
        while s.ended.is_none() {
            let c = sent(&s);
            assert_eq!(c.len(), 1, "one at a time");
            n += 1;
            v = (v + if c[0] == Command::VolumeUp { step } else { -step }).clamp(0.0, 1.0);
            top = top.max(v);
            s = p.update(&up(0, 2, &v.to_string()), t);
        }
        (end(s), top, n)
    }

    #[test]
    fn the_volume_ends_at_or_below_what_was_asked() {
        for step in [1.0 / 16.0, 0.05, 1.0 / 32.0] {
            for (from, to) in [(0.5, 0.25), (0.25, 0.6), (0.1, 0.13), (0.9, 0.0), (0.0, 1.0), (0.3, 0.31)] {
                let (o, top, _) = turn(from, to, step);
                let v = o.volume.unwrap();
                assert_eq!(o.done, Played::Yes, "{from} to {to} by {step}");
                assert!(v <= to + 0.01 && v > to - step - 0.01, "{from} to {to} by {step}: {v}");
                assert!(top <= from.max(to) + step + 0.01);
            }
        }
        assert_eq!(turn(0.0, 1.0, 0.001).0.done, Played::NotConfirmed, "not without end");
    }

    #[test]
    fn a_volume_that_does_not_move_gets_one_step() {
        let (mut p, t) = player(PLAYING);
        assert_eq!(sent(&p.wish(1, wish(Play::Volume(0.1)), t)), [Command::VolumeDown]);
        assert!(p.update(&up(0, 2, "0.5"), t).write.is_empty(), "the same again is no move");
        let s = p.tick(t + STEP);
        assert!(s.write.is_empty());
        assert_eq!(end(s).done, Played::NotConfirmed);
        assert_eq!(error(p.wish(2, wish(Play::Volume(0.8)), t)).code, Code::NotPermitted);
        assert_eq!(error(p.wish(2, sure(Play::Volume(f32::NAN)), t)).code, Code::BadRequest);
        p.update(&up(0, 2, ""), t);
        assert!(error(p.wish(2, wish(Play::Volume(0.1)), t)).detail.contains("how loud"));
    }

    #[test]
    fn the_title_is_asked_for_only_when_somebody_looks() {
        let (mut p, t) = player(PLAYING);
        assert!(!p.start().contains(&Put::Watch(wire::WATCH_TRACK)));
        let s = p.look(1, t);
        assert_eq!(s.write, [Put::Watch(wire::WATCH_TRACK)]);
        assert!(s.looks.is_empty());
        for (a, v) in [(0, "Band"), (1, "Record"), (2, "Song")] {
            assert!(p.update(&up(2, a, v), t).looks.is_empty());
        }
        let s = p.update(&up(2, 3, "200"), t + Duration::from_secs(10));
        let (1, now) = &s.looks[0] else { panic!() };
        assert_eq!((now.title.as_str(), now.artist.as_str(), now.duration), ("Song", "Band", Some(200.0)));
        assert!((now.position.unwrap() - 60.0).abs() < 0.1);
        assert!(!format!("{now:?} {s:?}").contains("Song"));
        assert_eq!(p.look(2, t).looks.len(), 1, "known now");
        // a phone that says nothing
        let mut p = Player::default();
        p.look(3, t);
        assert_eq!(p.tick(t + TOLD).looks, [(3, Playing::default())]);
    }

    #[test]
    fn a_cut_value_is_read_whole_unless_it_changed() {
        let (mut p, t) = player(PLAYING);
        let s = p.update(&[&[2, 2, 1], "A long".as_bytes()].concat(), t);
        assert_eq!(s.whole, Some((2, 2)));
        p.look(1, t);
        for a in [0, 1, 3] {
            assert!(p.update(&up(2, a, ""), t).looks.is_empty(), "the title is still cut");
        }
        assert_eq!(p.whole(2, 2, Some(b"A long title"), t).looks[0].1.title, "A long title");
        assert_eq!(p.playing(t).title, "A long title");
        p.update(&up(2, 2, "Other"), t);
        p.whole(2, 2, Some(b"A long title"), t);
        assert_eq!(p.playing(t).title, "Other");
        p.whole(9, 200, Some(b"x"), t);
        p.whole(2, 200, None, t);
    }
}
