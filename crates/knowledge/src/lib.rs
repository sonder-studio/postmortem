use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const CODES: &str = include_str!("../../../rules/stopcodes.tsv");
const FAMILIES: &str = include_str!("../../../rules/families.json");
const DOCS: &str = "https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/";

#[derive(Debug, Deserialize)]
struct Family {
    title: String,
    summary: String,
    steps: Vec<(String, String)>,
}

struct Entry {
    name: &'static str,
    family: &'static str,
    page: &'static str,
    summary: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Explanation {
    pub code: u32,
    pub name: Option<&'static str>,
    pub area: &'static str,
    pub summary: &'static str,
    pub specific: bool,
    pub steps: Vec<(&'static str, &'static str)>,
    pub docs: Option<String>,
}

fn families() -> &'static HashMap<String, Family> {
    static F: OnceLock<HashMap<String, Family>> = OnceLock::new();
    F.get_or_init(|| serde_json::from_str(FAMILIES).expect("families.json is checked by tests"))
}

fn codes() -> &'static HashMap<u32, Entry> {
    static C: OnceLock<HashMap<u32, Entry>> = OnceLock::new();
    C.get_or_init(|| {
        CODES
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .map(|l| {
                let mut f = l.split('\t');
                let mut next = || f.next().expect("stopcodes.tsv is checked by tests");
                let code = u32::from_str_radix(next(), 16).expect("hex code");
                (
                    code,
                    Entry {
                        name: next(),
                        family: next(),
                        page: next(),
                        summary: next(),
                    },
                )
            })
            .collect()
    })
}

fn find(code: u32) -> Option<&'static Entry> {
    // 0x1000007E is 0x7E with a flag added, and so on.
    codes().get(&code).or_else(|| match code & 0xF000_0000 {
        0x1000_0000 => codes().get(&(code & 0x0FFF_FFFF)),
        _ => None,
    })
}

pub fn name(code: u32) -> Option<&'static str> {
    find(code).map(|e| e.name)
}

pub fn all() -> Vec<Explanation> {
    let mut list: Vec<u32> = codes().keys().copied().collect();
    list.sort_unstable();
    list.into_iter().map(explain).collect()
}

pub fn explain(code: u32) -> Explanation {
    let entry = find(code);
    let family = &families()[entry.map_or("windows", |e| e.family)];
    let own = entry.map_or("", |e| e.summary);
    Explanation {
        code,
        name: entry.map(|e| e.name),
        area: if entry.is_some() {
            &family.title
        } else {
            "Unknown code"
        },
        summary: match (entry, own) {
            (None, _) => "This code isn't in the library, so these are general steps.",
            (_, "") => &family.summary,
            _ => own,
        },
        specific: !own.is_empty(),
        steps: family
            .steps
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect(),
        docs: entry
            .filter(|e| !e.page.is_empty())
            .map(|e| format!("{DOCS}{}", e.page)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_complete() {
        let rows = CODES
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .count();
        assert_eq!(rows, codes().len(), "duplicate code");
        assert!(rows > 370);
        for (code, e) in codes() {
            assert!(
                families().contains_key(e.family),
                "{code:X}: no family {}",
                e.family
            );
            assert!(!e.name.is_empty());
            let x = explain(*code);
            assert!(!x.steps.is_empty() && !x.summary.is_empty());
        }
    }

    #[test]
    fn every_family_is_used() {
        for f in families().keys() {
            assert!(codes().values().any(|e| e.family == f), "{f} is unused");
        }
    }

    #[test]
    fn flagged_and_unknown_codes() {
        assert_eq!(name(0x1000_00D1), Some("DRIVER_IRQL_NOT_LESS_OR_EQUAL"));
        let x = explain(0x0ABC_DEF0);
        assert_eq!((x.name, x.docs), (None, None));
        assert!(!x.steps.is_empty());
    }

    #[test]
    fn storage_codes_say_back_up_first() {
        for c in [0x7A, 0x24, 0x51] {
            assert_eq!(explain(c).steps[0].0, "Back up your files", "{c:X}");
        }
    }
}
