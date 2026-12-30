//! The table, its JSON, and the comparison of two of them.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

use crate::load::{BUSY, Load};

/// Slower than this at p95 fails the comparison (PRD 13.3).
const MORE: f64 = 1.10;
/// Microseconds of scheduling noise are 10% of the smallest rows: a rise must also be this many ms.
const LEAST_MS: f64 = 0.02;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// Stable: comparisons go by it.
    pub id: String,
    pub what: String,
    /// p50 and p95 in ms, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timed: Option<Timed>,
    /// Why it was not measured, or what to know about the figure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timed {
    pub samples: usize,
    pub p50_ms: f64,
    pub p95_ms: f64,
    /// None: over too soon to tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Load>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub version: String,
    pub cpu: String,
    pub threads: usize,
    pub picture: (u32, u32),
    /// In the half second before the first row.
    pub before: Load,
    /// Over the whole run. `others` counts the shims we started, too.
    pub during: Load,
    pub rows: Vec<Row>,
}

impl Row {
    pub fn timed(id: &str, what: &str, target: Option<(f64, f64)>, ms: Vec<f64>, cpu: Option<Load>) -> Row {
        let mut r = Row { id: id.into(), what: what.into(), target, ..Row::default() };
        match quantiles(ms) {
            Some((samples, p50_ms, p95_ms)) => r.timed = Some(Timed { samples, p50_ms, p95_ms, cpu }),
            None => r.note = Some("nothing to measure".into()),
        }
        r
    }

    pub fn skipped(id: &str, what: &str, target: Option<(f64, f64)>, why: impl Into<String>) -> Row {
        Row { id: id.into(), what: what.into(), target, note: Some(why.into()), timed: None }
    }

    fn met(&self) -> Option<bool> {
        let ((a, b), t) = (self.target?, self.timed?);
        Some(t.p50_ms <= a && t.p95_ms <= b)
    }
}

/// Count, p50 and p95, nearest rank.
fn quantiles(mut v: Vec<f64>) -> Option<(usize, f64, f64)> {
    v.retain(|x| x.is_finite());
    v.sort_by(f64::total_cmp);
    let at = |p: f64| v.get(((v.len() as f64 * p).ceil() as usize).saturating_sub(1)).copied();
    Some((v.len(), at(0.5)?, at(0.95)?))
}

fn ms(v: f64) -> String {
    match v {
        v if v < 1.0 => format!("{v:.3}"),
        v if v < 100.0 => format!("{v:.1}"),
        v => format!("{v:.0}"),
    }
}

impl Report {
    /// Something else kept the CPU busy enough to doubt the figures.
    pub fn busy(&self) -> bool {
        self.before.others > BUSY || self.rows.iter().filter_map(|r| r.timed?.cpu).any(|c| c.others > BUSY)
    }

    pub fn text(&self) -> String {
        let mut o = String::new();
        let (w, h) = self.picture;
        let _ = writeln!(o, "iphone-mcp {}, {} ({} threads), pictures {w} x {h}", self.version, self.cpu, self.threads);
        let _ = writeln!(
            o,
            "CPU use: {:.0}% before the run; {:.0}% during it, {:.0}% by other programs",
            self.before.total, self.during.total, self.during.others
        );
        if self.busy() {
            let _ = writeln!(o, "THE PC WAS BUSY: other programs used more than {BUSY:.0}% of the CPU at some point. Not a valid baseline.");
        }
        let _ = writeln!(o, "\n{:<44} {:>9} {:>9}  {:<13} {:<5} {:>6} {:>7}", "ms", "p50", "p95", "target", "met", "n", "others");
        for r in &self.rows {
            let target = r.target.map(|(a, b)| format!("{a} / {b}")).unwrap_or_default();
            match r.timed {
                Some(t) => {
                    let others = t.cpu.map_or("?".into(), |c| format!("{:.0}%", c.others));
                    let met = r.met().map_or("", |m| if m { "yes" } else { "NO" });
                    let _ = writeln!(o, "{:<44} {:>9} {:>9}  {target:<13} {met:<5} {:>6} {:>7}", r.what, ms(t.p50_ms), ms(t.p95_ms), t.samples, others);
                    if let Some(n) = &r.note {
                        let _ = writeln!(o, "    {n}");
                    }
                }
                None => {
                    let _ = writeln!(o, "{:<44} {:>9} {:>9}  {target:<13} not measured: {}", r.what, "-", "-", r.note.as_deref().unwrap_or("?"));
                }
            }
        }
        o
    }
}

/// Several runs of the same build as one: the median of each row's p50 and p95.
pub fn merge(mut runs: Vec<Report>) -> Option<Report> {
    let mid = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let mut first = if runs.is_empty() { return None } else { runs.remove(0) };
    for r in &mut first.rows {
        let Some(t) = &mut r.timed else { continue };
        let all: Vec<Timed> = std::iter::once(*t).chain(runs.iter().flat_map(|o| &o.rows).filter(|o| o.id == r.id).filter_map(|o| o.timed)).collect();
        t.p50_ms = mid(all.iter().map(|t| t.p50_ms).collect());
        t.p95_ms = mid(all.iter().map(|t| t.p95_ms).collect());
        t.samples = all.iter().map(|t| t.samples).sum();
        t.cpu = all.iter().filter_map(|t| t.cpu).max_by(|a, b| a.others.total_cmp(&b.others));
    }
    Some(first)
}

/// The comparison as text, and the ids of the rows that got slower.
pub fn compare(base: &Report, new: &Report) -> Result<(String, Vec<String>), String> {
    if (&base.cpu, base.threads, base.picture) != (&new.cpu, new.threads, new.picture) {
        return Err(format!(
            "these runs can't be compared: {} ({} threads, {:?}) against {} ({} threads, {:?})",
            base.cpu, base.threads, base.picture, new.cpu, new.threads, new.picture
        ));
    }
    let mut o = format!("{:<44} {:>9} {:>9} {:>8}\n", "p95, ms", "before", "now", "change");
    let (mut slower, mut compared) = (Vec::new(), 0);
    for b in &base.rows {
        let Some(was) = b.timed else { continue };
        let Some(is) = new.rows.iter().find(|r| r.id == b.id).and_then(|r| r.timed) else {
            let _ = writeln!(o, "{:<44} {:>9} {:>9}", b.what, ms(was.p95_ms), "gone");
            continue;
        };
        compared += 1;
        let bad = is.p95_ms > was.p95_ms * MORE && is.p95_ms - was.p95_ms > LEAST_MS;
        let change = (is.p95_ms / was.p95_ms.max(1e-9) - 1.0) * 100.0;
        let _ = writeln!(o, "{:<44} {:>9} {:>9} {change:>+7.0}%{}", b.what, ms(was.p95_ms), ms(is.p95_ms), if bad { "  SLOWER" } else { "" });
        if bad {
            slower.push(b.id.clone());
        }
    }
    if compared == 0 {
        return Err("the two runs have no measured row in common".into());
    }
    if base.busy() || new.busy() {
        let _ = writeln!(o, "The PC was busy during at least one run, so a change may be noise.");
    }
    Ok((o, slower))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(rows: &[(&str, f64)]) -> Report {
        let rows = rows.iter().map(|(id, p95)| Row::timed(id, id, None, vec![*p95; 3], None)).collect();
        Report { cpu: "x".into(), threads: 4, picture: (2, 4), rows, ..Report::default() }
    }

    fn slower(a: &[(&str, f64)], b: &[(&str, f64)]) -> Vec<String> {
        compare(&report(a), &report(b)).unwrap().1
    }

    #[test]
    fn ten_percent_is_the_line() {
        assert!(slower(&[("a", 10.0)], &[("a", 10.99)]).is_empty());
        assert_eq!(slower(&[("a", 10.0), ("b", 5.0)], &[("b", 5.0), ("a", 11.01)]), ["a"]);
        assert!(slower(&[("a", 10.0)], &[("a", 1.0)]).is_empty());
        // 100% of nearly nothing
        assert!(slower(&[("a", 0.004)], &[("a", 0.008)]).is_empty());
    }

    #[test]
    fn a_row_that_went_missing_is_named() {
        let (t, s) = compare(&report(&[("a", 1.0), ("b", 1.0)]), &report(&[("a", 1.0)])).unwrap();
        assert!(t.contains("gone") && s.is_empty());
    }

    #[test]
    fn different_pcs_or_nothing_in_common_is_an_error() {
        let a = report(&[("a", 1.0)]);
        assert!(compare(&a, &Report { cpu: "y".into(), ..a.clone() }).is_err());
        assert!(compare(&a, &Report { picture: (1, 1), ..a.clone() }).is_err());
        assert!(compare(&a, &report(&[("b", 1.0)])).is_err());
    }

    #[test]
    fn runs_merge_to_the_median() {
        let m = merge(vec![report(&[("a", 9.0)]), report(&[("a", 1.0)]), report(&[("a", 2.0)])]).unwrap();
        let t = m.rows[0].timed.unwrap();
        assert_eq!((t.p95_ms, t.samples), (2.0, 9));
        assert!(merge(Vec::new()).is_none());
    }

    #[test]
    fn quantiles_by_nearest_rank() {
        assert_eq!(quantiles((1..=100).map(f64::from).collect()), Some((100, 50.0, 95.0)));
        assert_eq!(quantiles(vec![3.0]), Some((1, 3.0, 3.0)));
        assert_eq!(quantiles(vec![f64::NAN]), None);
    }

    #[test]
    fn the_table_says_when_the_pc_was_busy() {
        let mut r = report(&[("a", 1.0)]);
        r.rows.push(Row::skipped("b", "b", Some((1.0, 2.0)), "needs a phone"));
        assert!(!r.text().contains("BUSY"));
        assert!(r.text().contains("not measured: needs a phone"));
        r.before.others = 40.0;
        assert!(r.text().contains("BUSY"));
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Report>(&j).unwrap().rows, r.rows);
    }
}
