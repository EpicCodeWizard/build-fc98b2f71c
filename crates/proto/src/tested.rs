//! What was tried on a real iPhone, what only on a simulated one, and what never. One list, `tested.txt`, for README, `doctor` and the
//! agent's `help`, so that none of them can promise more than the others.

use std::fmt::Write;

const LIST: &str = include_str!("tested.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Phone,
    /// On a real iPhone, and it fell short, or only a part of it ran.
    Limit,
    Simulator,
    Never,
}

impl Place {
    const ALL: [Place; 4] = [Place::Phone, Place::Limit, Place::Simulator, Place::Never];

    pub fn words(self) -> &'static str {
        match self {
            Place::Phone => "Works on a real iPhone",
            Place::Limit => "Ran on a real iPhone, with limits",
            Place::Simulator => "Only with a simulated iPhone",
            Place::Never => "Never tried",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub place: Place,
    pub what: &'static str,
    pub known: &'static str,
}

fn lines() -> impl Iterator<Item = Vec<&'static str>> {
    LIST.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split('|').map(str::trim).collect())
}

pub fn rows() -> Vec<Row> {
    lines()
        .filter_map(|l| {
            let place = match l[0] {
                "phone" => Place::Phone,
                "limit" => Place::Limit,
                "simulator" => Place::Simulator,
                "never" => Place::Never,
                _ => return None,
            };
            Some(Row { place, what: l.get(1)?, known: l.get(2).copied().unwrap_or_default() })
        })
        .collect()
}

/// The iPhones of the tests: product, name and iOS version.
fn phones() -> Vec<[&'static str; 3]> {
    lines().filter(|l| l[0] == "on").filter_map(|l| l[1..].try_into().ok()).collect()
}

/// What was used, in one sentence.
pub fn on() -> String {
    let phones: Vec<_> = phones().iter().map(|[_, name, ios]| format!("{name} with iOS {ios}")).collect();
    let pcs: Vec<_> = lines().filter(|l| l[0] == "pc").filter_map(|l| l.get(1).copied()).collect();
    format!("Tested with {} on {}", phones.join(", "), pcs.join(", "))
}

/// Whether this very iPhone is one that was tested. `model`: its name or product. None: it doesn't say what it is.
pub fn same(model: &str, ios: &str) -> Option<String> {
    if model.is_empty() || ios.is_empty() {
        return None;
    }
    let of_model: Vec<_> = phones().into_iter().filter(|p| p[0] == model || p[1] == model).collect();
    let said = if of_model.iter().any(|p| p[2] == ios) {
        format!("This model with iOS {ios} is one that the tests ran on")
    } else if !of_model.is_empty() {
        format!("This model was tested, but not with iOS {ios}. {}", on())
    } else {
        format!("Never tried on this model with iOS {ios}: it may well work. {}", on())
    };
    Some(said)
}

/// For a terminal and for an agent.
pub fn text() -> String {
    let mut s = format!("{}.", on());
    for p in Place::ALL {
        let _ = write!(s, "\n\n{}", p.words());
        for r in rows().iter().filter(|r| r.place == p) {
            let _ = write!(s, "\n- {}{}{}", r.what, if r.known.is_empty() { "" } else { ": " }, r.known);
        }
    }
    s
}

/// The table in README. crates/cli/tests/readme.rs compares the two.
pub fn markdown() -> String {
    let mut s = format!("{}.\n\n| | What | What is known |\n| --- | --- | --- |", on());
    for r in rows() {
        let _ = write!(s, "\n| {} | {} | {} |", r.place.words(), r.what, r.known);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_list_is_understood() {
        assert_eq!(rows().len() + phones().len() + 1, lines().count(), "one line for the PC");
        assert!(lines().all(|l| l.len() <= 4 && !l[1].is_empty()));
        for p in Place::ALL {
            assert!(rows().iter().any(|r| r.place == p), "{p:?}");
            assert!(text().contains(p.words()));
        }
        // of what really ran it has to be said when and with what
        assert!(rows().iter().filter(|r| matches!(r.place, Place::Phone | Place::Limit)).all(|r| !r.known.is_empty()));
    }

    #[test]
    fn only_the_tested_pair_is_called_tested() {
        let [product, name, ios] = phones()[0];
        for m in [product, name] {
            assert!(same(m, ios).unwrap().contains("tests ran on"));
            assert!(same(m, "18.1").unwrap().contains("but not with iOS 18.1"));
        }
        assert!(same("iPhone 13", ios).unwrap().starts_with("Never tried"));
        assert_eq!((same("", ios), same(name, "")), (None, None));
    }
}
