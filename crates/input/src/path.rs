//! Where the finger is at each report of a drag.

use phone::Point;

/// Reports at the end of a flick that move at exactly the release speed: iOS measures it there.
const TAIL: usize = 3;

/// The part of the way done after report `i` of `n`, from a standstill. A drag ends at a
/// standstill too (least jerk). A flick lets go at exactly the mean speed, length over time, held
/// for the last reports; to make up for the start it is a third faster on the way.
pub fn eased(i: usize, n: usize, flick: bool) -> f64 {
    let t = i as f64 / n as f64;
    if !flick {
        return smooth::finger::ease(t);
    }
    let tail = TAIL.min(n / 2);
    if i + tail >= n {
        return t;
    }
    // 0 at 0 with no speed, 1 at 1 with speed 1
    let run = (n - tail) as f64 / n as f64;
    let u = t / run;
    run * u * u * (2.0 - u)
}

/// A line through points, walked by its length on the glass.
pub struct Path {
    points: Vec<Point>,
    /// Length up to each point.
    upto: Vec<f64>,
}

impl Path {
    /// `aspect`: height over width of the axes the points are fractions of. None when empty.
    pub fn new(points: Vec<Point>, aspect: f64) -> Option<Path> {
        let mut upto = vec![0.0];
        for w in points.windows(2) {
            upto.push(upto[upto.len() - 1] + (w[1].0 - w[0].0).hypot((w[1].1 - w[0].1) * aspect));
        }
        (!points.is_empty()).then_some(Path { points, upto })
    }

    /// The place after the part `k` of the way.
    pub fn at(&self, k: f64) -> Point {
        let last = self.points.len() - 1;
        let want = k * self.upto[last];
        let i = self.upto.partition_point(|l| *l <= want);
        if i > last {
            return self.points[last];
        }
        let (a, b) = (self.points[i - 1], self.points[i]);
        let f = (want - self.upto[i - 1]) / (self.upto[i] - self.upto[i - 1]);
        (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
    }
}

impl Path {
    /// The part `k` of the whole way further than the end.
    pub fn further(&self, k: f64) -> Point {
        self.past(k * self.upto[self.upto.len() - 1])
    }

    /// `by` widths of the screen further than the end, in the direction it was reached.
    pub fn past(&self, by: f64) -> Point {
        let end = self.points[self.points.len() - 1];
        let Some(i) = self.upto.windows(2).rposition(|w| w[1] > w[0]) else { return end };
        let (a, b, f) = (self.points[i], self.points[i + 1], by / (self.upto[i + 1] - self.upto[i]));
        (end.0 + (b.0 - a.0) * f, end.1 + (b.1 - a.1) * f)
    }
}

/// A place on a picture turned clockwise by `turns` quarters, back on the upright one.
pub fn unturn((x, y): Point, turns: u8) -> Point {
    match turns % 4 {
        0 => (x, y),
        1 => (y, 1.0 - x),
        2 => (1.0 - x, 1.0 - y),
        _ => (1.0 - y, x),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(n: usize, flick: bool) -> Vec<f64> {
        (1..=n).map(|i| (eased(i, n, flick) - eased(i - 1, n, flick)) * n as f64).collect()
    }

    #[test]
    fn a_flick_lets_go_at_exactly_the_mean_speed() {
        for n in 6..200 {
            let s = steps(n, true);
            assert!(s[n - 3..].iter().all(|v| (v - 1.0).abs() < 1e-9), "{n}: {s:?}");
            assert!(s.iter().all(|v| *v > 0.0 && *v < 1.4), "{n}: {s:?}");
        }
    }

    #[test]
    fn speeds_change_without_jumps() {
        for flick in [false, true] {
            let s = steps(40, flick);
            assert!(s[0] < 0.2, "from a standstill");
            assert!(s.windows(2).all(|w| (w[1] - w[0]).abs() < 0.2), "{s:?}");
        }
        assert!(steps(40, false)[39] < 0.2, "to a standstill");
    }

    #[test]
    fn every_length_ends_at_the_end() {
        for n in 1..50 {
            for flick in [false, true] {
                assert_eq!(eased(0, n, flick), 0.0);
                assert!((eased(n, n, flick) - 1.0).abs() < 1e-12);
                assert!(steps(n, flick).iter().all(|v| *v >= 0.0));
            }
        }
    }

    #[test]
    fn a_path_is_walked_by_length_on_the_glass() {
        // twice as high as wide: the second leg is twice the first
        let p = Path::new(vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.5)], 2.0).unwrap();
        assert_eq!(p.at(0.0), (0.0, 0.0));
        assert_eq!(p.at(1.0 / 3.0), (0.5, 0.0));
        let half = p.at(2.0 / 3.0);
        assert!((half.0 - 0.5).abs() < 1e-9 && (half.1 - 0.25).abs() < 1e-9);
        assert_eq!(p.at(1.0), (0.5, 0.5));
        // points on top of each other
        let p = Path::new(vec![(0.2, 0.2); 3], 2.0).unwrap();
        assert_eq!((p.at(0.0), p.at(0.5), p.at(1.0)), ((0.2, 0.2), (0.2, 0.2), (0.2, 0.2)));
        assert_eq!(p.past(0.1), (0.2, 0.2));
        assert!(Path::new(vec![], 2.0).is_none());
        // half as far in fractions of the height
        let p = Path::new(vec![(0.0, 0.0), (0.5, 0.0), (0.5, 0.5)], 2.0).unwrap().past(0.1);
        assert!((p.0 - 0.5).abs() < 1e-9 && (p.1 - 0.55).abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn unturning_a_turned_picture() {
        // the upright picture's top left corner, seen on the turned ones
        for (turns, seen) in [(0, (0.0, 0.0)), (1, (1.0, 0.0)), (2, (1.0, 1.0)), (3, (0.0, 1.0))] {
            assert_eq!(unturn(seen, turns), (0.0, 0.0), "{turns}");
        }
        assert_eq!(unturn((0.25, 0.1), 1), (0.1, 0.75));
        assert_eq!(unturn((0.25, 0.1), 3), (0.9, 0.25));
    }
}
