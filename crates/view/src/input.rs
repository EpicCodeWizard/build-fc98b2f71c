//! What the user does on the control page, on its way to the phone. Bluetooth takes about 66 reports a second and a mouse sends
//! up to a thousand: of moves that wait only the last place counts, turns of the wheel are added up, and presses keep their
//! order and are never left out.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::lock;

/// Fractions of the picture as it was shown, from its top left.
pub type At = (f64, f64);

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    To(At),
    /// Exactly these are down now: 1 left, 2 right. `wide`: on a picture that lay on its side.
    Buttons { at: At, down: u8, wide: bool },
    /// So far the content goes on, as fractions of the picture's width and height.
    Wheel { at: At, dx: f64, dy: f64 },
    /// Exactly these are down now: HID's modifiers and one key, 0 for none.
    Keys { mods: u8, key: u8 },
    /// Typed or pasted, for what no key of the phone's keyboard stands for.
    Text(String),
    Do(Act),
    /// The switch for real touch.
    Touch(bool),
    /// Exactly these fingers are down now, each in its slot from down to up. `moved`: the same ones as before.
    Fingers { at: [Option<At>; 3], moved: bool },
    /// The page lost sight of what is down.
    LetGo,
}

/// Which slots have a finger, as bits.
pub fn down(at: &[Option<At>; 3]) -> u8 {
    at.iter().enumerate().fold(0, |n, (i, f)| n | (f.is_some() as u8) << i)
}

/// The buttons of the page, for what a browser keeps to itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Home,
    AppSwitcher,
    Spotlight,
}

/// More than this waits only if the phone takes nothing any more.
const MOST: usize = 2000;

impl Input {
    /// None: no page of ours sends that.
    pub fn read(b: &[u8]) -> Option<Input> {
        let place = |i: usize| {
            let v = |i: usize| b.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as f64 / u16::MAX as f64);
            Some((v(i)?, v(i + 2)?))
        };
        let far = |i: usize| b.get(i..i + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64).filter(|v| v.abs() <= 20.0);
        match (b.first()?, b.len()) {
            (1, 5) => Some(Input::To(place(1)?)),
            (2, 7) if b[1] < 4 && b[2] < 2 => Some(Input::Buttons { down: b[1], wide: b[2] == 1, at: place(3)? }),
            (3, 13) => Some(Input::Wheel { at: place(1)?, dx: far(5)?, dy: far(9)? }),
            (4, 1) => Some(Input::LetGo),
            (5, 3) if b[1] < 16 && b[2] < 0xe0 => Some(Input::Keys { mods: b[1], key: b[2] }),
            (6, 2..) => {
                // nothing that a keyboard doesn't have, whatever was pasted
                let s: String = std::str::from_utf8(&b[1..]).ok()?.replace("\r\n", "\n").chars().map(|c| if c == '\r' { '\n' } else { c }).filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
                (!s.is_empty()).then_some(Input::Text(s))
            }
            (8, n) if n > 1 && b[1] < 8 && n == 2 + 4 * b[1].count_ones() as usize => {
                let (mut at, mut from) = ([None; 3], 2);
                for (i, f) in at.iter_mut().enumerate() {
                    if b[1] >> i & 1 == 1 {
                        *f = Some(place(from)?);
                        from += 4;
                    }
                }
                Some(Input::Fingers { at, moved: false })
            }
            (9, 2) if b[1] < 2 => Some(Input::Touch(b[1] == 1)),
            (7, 2) => Some(Input::Do([Act::Home, Act::AppSwitcher, Act::Spotlight].get(b[1] as usize).copied()?)),
            _ => None,
        }
    }
}

struct State {
    q: VecDeque<Input>,
    heard: Instant,
    gone: bool,
}

pub struct Queue(Mutex<State>, Condvar);

impl Queue {
    pub fn new() -> Queue {
        Queue(Mutex::new(State { q: VecDeque::new(), heard: Instant::now(), gone: false }), Condvar::new())
    }

    /// False: too much waits.
    pub fn push(&self, i: Input) -> bool {
        let mut s = lock(&self.0);
        match i {
            Input::To(n) => match s.q.back_mut() {
                Some(Input::To(p)) => *p = n,
                _ => s.q.push_back(Input::To(n)),
            },
            Input::Wheel { at: a, dx: x, dy: y } => match s.q.back_mut() {
                Some(Input::Wheel { at, dx, dy }) => (*at, *dx, *dy) = (a, *dx + x, *dy + y),
                _ => s.q.push_back(Input::Wheel { at: a, dx: x, dy: y }),
            },
            Input::Fingers { at: n, moved: true } => match s.q.back_mut() {
                Some(Input::Fingers { at, moved: true }) => *at = n,
                _ => s.q.push_back(Input::Fingers { at: n, moved: true }),
            },
            Input::LetGo => {
                s.q.clear();
                s.q.push_back(Input::LetGo);
            }
            i => s.q.push_back(i),
        }
        let room = s.q.len() < MOST;
        drop(s);
        self.1.notify_all();
        room
    }

    pub fn heard(&self) {
        lock(&self.0).heard = Instant::now();
    }

    pub fn silent_for(&self) -> Duration {
        lock(&self.0).heard.elapsed()
    }

    pub fn end(&self) {
        lock(&self.0).gone = true;
        self.1.notify_all();
    }

    pub fn gone(&self) -> bool {
        lock(&self.0).gone
    }

    pub fn next(&self, most: Duration) -> Option<Input> {
        let s = lock(&self.0);
        let (mut s, _) = self.1.wait_timeout_while(s, most, |s| s.q.is_empty() && !s.gone).unwrap_or_else(|e| e.into_inner());
        s.q.pop_front()
    }
}

/// How long Windows has seen no key, mouse or touch. An agent that works a page from inside of the browser moves nothing there.
/// None: Windows doesn't say.
pub fn idle() -> Option<Duration> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: a struct that says its size.
    unsafe { GetLastInputInfo(&mut i).as_bool().then(|| Duration::from_millis(GetTickCount().wrapping_sub(i.dwTime) as u64)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(q: &Queue) -> Vec<Input> {
        std::iter::from_fn(|| q.next(Duration::ZERO)).collect()
    }

    #[test]
    fn moves_give_way_and_nothing_else_does() {
        let q = Queue::new();
        let b = |down, x| Input::Buttons { at: (x, 0.0), down, wide: false };
        let w = |x, dy| Input::Wheel { at: (x, 0.0), dx: 0.25, dy };
        for i in [Input::To((0.1, 0.0)), Input::To((0.2, 0.0)), b(1, 0.2), Input::To((0.3, 0.0)), Input::To((0.4, 0.0)), Input::To((0.5, 0.0)), b(0, 0.5), b(1, 0.5), b(0, 0.5), w(0.5, 0.5), w(0.6, -0.125), w(0.7, 1.0)] {
            assert!(q.push(i));
        }
        assert_eq!(all(&q), [Input::To((0.2, 0.0)), b(1, 0.2), Input::To((0.5, 0.0)), b(0, 0.5), b(1, 0.5), b(0, 0.5), Input::Wheel { at: (0.7, 0.0), dx: 0.75, dy: 1.375 }]);
        // where a finger came down is never merged away
        let f = |x: f64, moved| Input::Fingers { at: [Some((x, 0.0)), None, None], moved };
        let none = Input::Fingers { at: [None; 3], moved: false };
        for i in [f(0.1, false), f(0.2, true), f(0.3, true), none.clone(), f(0.4, false)] {
            q.push(i);
        }
        assert_eq!(all(&q), [f(0.1, false), f(0.3, true), none, f(0.4, false)]);
        q.push(b(1, 0.0));
        q.push(Input::LetGo);
        assert_eq!(all(&q), [Input::LetGo], "what waited is not pressed any more");
        assert!((0..MOST + 1).map(|i| q.push(b((i % 2) as u8, 0.0))).any(|r| !r));
    }

    #[test]
    fn only_our_own_messages() {
        assert_eq!(Input::read(&[1, 0, 0, 255, 255]), Some(Input::To((0.0, 1.0))));
        assert_eq!(Input::read(&[2, 1, 1, 255, 255, 0, 0]), Some(Input::Buttons { at: (1.0, 0.0), down: 1, wide: true }));
        let wheel = |dy: f32| [&[3, 0, 0, 0, 0, 0, 0, 0, 0][..], &dy.to_le_bytes()].concat();
        assert_eq!(Input::read(&wheel(0.5)), Some(Input::Wheel { at: (0.0, 0.0), dx: 0.0, dy: 0.5 }));
        assert_eq!(Input::read(&[4]), Some(Input::LetGo));
        assert_eq!(Input::read(&[5, 8, 4]), Some(Input::Keys { mods: 8, key: 4 }));
        assert_eq!(Input::read("\u{6}a\r\nb\rc\u{1b}[2J\u{0}é".as_bytes()), Some(Input::Text("a\nb\nc[2Jé".into())));
        assert_eq!(Input::read(&[7, 1]), Some(Input::Do(Act::AppSwitcher)));
        assert_eq!(Input::read(&[9, 1]), Some(Input::Touch(true)));
        assert_eq!(Input::read(&[8, 0]), Some(Input::Fingers { at: [None; 3], moved: false }));
        assert_eq!(Input::read(&[8, 5, 255, 255, 0, 0, 0, 0, 255, 255]), Some(Input::Fingers { at: [Some((1.0, 0.0)), None, Some((0.0, 1.0))], moved: false }));
        for bad in [&[][..], &[0], &[5, 16, 4], &[5, 0, 0xe0], &[6], &[6, 0xff], &[6, 7], &[7, 3], &[1, 0], &[2, 9, 0, 0, 0, 0, 0], &[2, 1, 7, 0, 0, 0, 0], &[4, 4], &[9; 5], &[9, 2], &[8], &[8, 8], &[8, 1], &[8, 1, 0, 0, 0], &[8, 0, 0, 0, 0, 0], &wheel(f32::NAN), &wheel(f32::INFINITY), &wheel(1e9)] {
            assert_eq!(Input::read(bad), None, "{bad:?}");
        }
    }
}
