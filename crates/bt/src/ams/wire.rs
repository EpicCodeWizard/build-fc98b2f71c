//! AMS bytes: remote commands, what is asked to be told, and what the phone then tells.

use phone::PlayState;

pub const SERVICE: u128 = 0x89D3502B_0F36_433A_8EF4_C502AD55F8DC;
pub const REMOTE_COMMAND: u128 = 0x9B3C81D8_57B1_4A8A_B8DF_0E56F7CA51C2;
pub const ENTITY_UPDATE: u128 = 0x2F7CABCE_808D_411F_9A0C_BB92BA96C102;
pub const ENTITY_ATTRIBUTE: u128 = 0xC6B2F38C_23AB_46D8_A6AB_A3A870BBD5D7;

/// The service has a command 2 that plays or pauses, whichever it is not. It is left out on purpose: sent twice, or with an
/// old state in mind, it starts music.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    Play = 0,
    Pause = 1,
    Next = 3,
    Previous = 4,
    VolumeUp = 5,
    VolumeDown = 6,
}

pub const PLAYER: u8 = 0;
pub const QUEUE: u8 = 1;
pub const TRACK: u8 = 2;

pub const PLAYER_NAME: u8 = 0;
pub const PLAYER_STATE: u8 = 1;
pub const PLAYER_VOLUME: u8 = 2;
pub const QUEUE_INDEX: u8 = 0;
pub const ARTIST: u8 = 0;
pub const ALBUM: u8 = 1;
pub const TITLE: u8 = 2;
pub const DURATION: u8 = 3;

/// Written to Entity Update: tell me about these. Nothing private in it but the player's name.
pub const WATCH_PLAYER: &[u8] = &[PLAYER, PLAYER_NAME, PLAYER_STATE, PLAYER_VOLUME];
pub const WATCH_QUEUE: &[u8] = &[QUEUE, QUEUE_INDEX];
/// What is played. Only once somebody asks for it.
pub const WATCH_TRACK: &[u8] = &[TRACK, ARTIST, ALBUM, TITLE, DURATION];

#[derive(Clone, PartialEq, Eq)]
pub struct Update {
    pub entity: u8,
    pub attribute: u8,
    pub cut: bool,
    pub value: String,
}

impl Update {
    pub fn parse(b: &[u8]) -> Option<Update> {
        let (&[entity, attribute, flags], value) = b.split_first_chunk::<3>()?;
        let cut = flags & 1 != 0;
        let mut value = String::from_utf8_lossy(value).into_owned();
        // cut in the middle of a letter
        while cut && value.ends_with(char::REPLACEMENT_CHARACTER) {
            value.pop();
        }
        Some(Update { entity, attribute, cut, value })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    pub state: PlayState,
    pub rate: f32,
    /// Seconds, when it was sent.
    pub elapsed: f32,
}

fn number(s: &str) -> Option<f32> {
    s.trim().parse::<f32>().ok().filter(|n| n.is_finite())
}

/// `1,1.0,34.7`: state, rate, elapsed time. Paused, but with a rate, is no state anybody should act on.
pub fn playback(s: &str) -> Option<Playback> {
    let mut p = s.split(',');
    let state = match p.next()?.trim() {
        "0" => PlayState::Paused,
        "1" => PlayState::Playing,
        "2" | "3" => PlayState::Winding,
        _ => return None,
    };
    let rate = p.next().map_or(Some(0.0), |r| if r.trim().is_empty() { Some(0.0) } else { number(r) })?;
    let elapsed = p.next().and_then(number).unwrap_or(0.0).max(0.0);
    (state != PlayState::Paused || rate == 0.0).then_some(Playback { state, rate, elapsed })
}

pub fn volume(s: &str) -> Option<f32> {
    number(s).filter(|v| (0.0..=1.0).contains(v))
}

pub fn duration(s: &str) -> Option<f32> {
    number(s).filter(|d| *d > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states() {
        assert_eq!(playback("1,1.0,34.7"), Some(Playback { state: PlayState::Playing, rate: 1.0, elapsed: 34.7 }));
        assert_eq!(playback("0,0,12").unwrap().state, PlayState::Paused);
        assert_eq!(playback("0,,").unwrap().state, PlayState::Paused);
        assert_eq!(playback("0").unwrap().elapsed, 0.0);
        assert_eq!(playback("3,8.0,1").unwrap().state, PlayState::Winding);
        for odd in ["", ",,", "4,1,1", "paused", "0,1.0,5", "0,NaN,5", "-1,0,0"] {
            assert_eq!(playback(odd), None, "{odd}");
        }
    }

    #[test]
    fn numbers() {
        assert_eq!(volume("0.4375"), Some(0.4375));
        for odd in ["", "inf", "NaN", "1.2", "-0.1", "x"] {
            assert_eq!(volume(odd), None, "{odd}");
        }
        assert_eq!(duration("220.5"), Some(220.5));
        assert_eq!(duration("0"), None);
    }

    #[test]
    fn updates() {
        let u = Update::parse(&[2, 2, 0, b'H', b'i']).unwrap();
        assert_eq!((u.entity, u.attribute, u.cut, &*u.value), (TRACK, TITLE, false, "Hi"));
        let mut cut = vec![2, 2, 1];
        cut.extend(&"Caf\u{e9}".as_bytes()[..4]);
        assert_eq!(Update::parse(&cut).unwrap().value, "Caf");
        assert_eq!(Update::parse(&[0, 0, 0]).unwrap().value, "");
        assert!(Update::parse(&[0, 0]).is_none());
    }

    #[test]
    fn random_bytes() {
        let mut x = 0x9E37_79B9u32;
        for _ in 0..20_000 {
            let b: Vec<u8> = (0..x % 24)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    if x >> 30 == 0 { (x >> 16) as u8 } else { b"0123.,-e"[(x >> 20) as usize % 8] }
                })
                .collect();
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if let Some(u) = Update::parse(&b) {
                let _ = (playback(&u.value), volume(&u.value), duration(&u.value));
            }
        }
    }
}
