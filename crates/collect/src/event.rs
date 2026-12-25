use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub time: DateTime<Utc>,
    pub record: i64,
    pub detail: Detail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Detail {
    KernelPower {
        code: u32,
        params: [u64; 4],
        sleep_in_progress: bool,
        power_button: bool,
    },
    BugCheck {
        code: u32,
        params: [u64; 4],
        dump_path: Option<String>,
    },
    UnexpectedShutdown {
        last_alive: Option<DateTime<Utc>>,
    },
    HardwareError {
        #[serde(default)]
        part: Part,
    },
    GpuError,
    DiskError {
        disk: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Processor,
    Memory,
    Device,
    #[default]
    Unknown,
}

impl Detail {
    pub fn kind(&self) -> &'static str {
        match self {
            Detail::KernelPower { .. } => "kernel_power",
            Detail::BugCheck { .. } => "bug_check",
            Detail::UnexpectedShutdown { .. } => "unexpected_shutdown",
            Detail::HardwareError { .. } => "hardware_error",
            Detail::GpuError => "gpu_error",
            Detail::DiskError { .. } => "disk_error",
        }
    }
}

pub fn parse_xml(xml: &str) -> Result<Option<Event>> {
    let doc = roxmltree::Document::parse(xml)?;
    let find = |name: &str| doc.descendants().find(|n| n.tag_name().name() == name);

    let provider = find("Provider")
        .and_then(|n| n.attribute("Name"))
        .unwrap_or("");
    let id: u32 = find("EventID")
        .and_then(|n| n.text())
        .unwrap_or("")
        .trim()
        .parse()?;
    let time = find("TimeCreated")
        .and_then(|n| n.attribute("SystemTime"))
        .ok_or("event has no timestamp")?;
    // The database stores microseconds, so drop the extra digit Windows gives us.
    let time = DateTime::parse_from_rfc3339(time)?
        .with_timezone(&Utc)
        .trunc_subsecs(6);
    let data = |name: &str| {
        doc.descendants()
            .find(|n| n.tag_name().name() == "Data" && n.attribute("Name") == Some(name))
            .and_then(|n| n.text())
            .map(str::trim)
    };
    let number = |name: &str| data(name).and_then(parse_number).unwrap_or(0);

    let record = find("EventRecordID")
        .and_then(|n| n.text())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);

    let detail = match (provider, id) {
        ("Microsoft-Windows-Kernel-Power", 41) => Detail::KernelPower {
            code: number("BugcheckCode") as u32,
            params: [
                number("BugcheckParameter1"),
                number("BugcheckParameter2"),
                number("BugcheckParameter3"),
                number("BugcheckParameter4"),
            ],
            sleep_in_progress: number("SleepInProgress") != 0,
            power_button: number("PowerButtonTimestamp") != 0
                || data("LongPowerButtonPressDetected") == Some("true"),
        },
        ("Microsoft-Windows-WER-SystemErrorReporting", 1001) => {
            let (code, params) = data("param1")
                .and_then(parse_bugcheck)
                .ok_or("unreadable stop code in event 1001")?;
            Detail::BugCheck {
                code,
                params,
                dump_path: data("param2").filter(|p| !p.is_empty()).map(str::to_owned),
            }
        }
        ("EventLog", 6008) => Detail::UnexpectedShutdown {
            last_alive: find("Binary")
                .and_then(|n| n.text())
                .and_then(parse_last_alive),
        },
        ("Microsoft-Windows-WHEA-Logger", _) => Detail::HardwareError {
            part: match id {
                18 | 19 | 28 | 29 => Part::Processor,
                22 | 23 | 46..=49 => Part::Memory,
                16 | 17 | 24..=27 | 40..=45 => Part::Device,
                _ => Part::Unknown,
            },
        },
        ("Display", 4101) | ("nvlddmkm", 13 | 14 | 153) => Detail::GpuError,
        ("disk", 7 | 11 | 51 | 153) => Detail::DiskError {
            disk: find("Data").and_then(|n| n.text()).and_then(parse_disk),
        },
        _ => return Ok(None),
    };
    Ok(Some(Event {
        time,
        record,
        detail,
    }))
}

// 0x1000007E is 0x7E with a flag added, and so on.
pub fn plain(code: u32) -> u32 {
    match code & 0xF000_0000 {
        0x1000_0000 => code & 0x0FFF_FFFF,
        _ => code,
    }
}

fn parse_disk(s: &str) -> Option<u32> {
    let rest = s.split_once("Harddisk")?.1;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn parse_number(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

fn parse_bugcheck(s: &str) -> Option<(u32, [u64; 4])> {
    let (code, rest) = s.split_once('(')?;
    let mut params = [0; 4];
    let mut parts = rest.trim_end().trim_end_matches(')').split(',');
    for p in &mut params {
        *p = parse_number(parts.next()?)?;
    }
    Some((u32::try_from(parse_number(code)?).ok()?, params))
}

// The text fields are locale-formatted, so read the binary copy.
fn parse_last_alive(hex: &str) -> Option<DateTime<Utc>> {
    let hex = hex.trim();
    if !hex.is_ascii() || hex.len() < 64 {
        return None;
    }
    let word = |i: usize| -> Option<u16> {
        let at = 32 + i * 4;
        let lo = u8::from_str_radix(&hex[at..at + 2], 16).ok()?;
        let hi = u8::from_str_radix(&hex[at + 2..at + 4], 16).ok()?;
        Some(u16::from_le_bytes([lo, hi]))
    };
    // Word 2 is the day of the week.
    NaiveDate::from_ymd_opt(word(0)?.into(), word(1)?.into(), word(3)?.into())?
        .and_hms_milli_opt(
            word(4)?.into(),
            word(5)?.into(),
            word(6)?.into(),
            word(7)?.into(),
        )
        .map(|t| t.and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(provider: &str, id: u32, data: &str) -> String {
        format!(
            "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System>\
             <Provider Name='{provider}'/><EventID>{id}</EventID>\
             <TimeCreated SystemTime='2026-11-30T21:13:28.5271722Z'/><EventRecordID>77</EventRecordID></System>\
             <EventData>{data}</EventData></Event>"
        )
    }

    #[test]
    fn reads_bug_check() {
        let e = parse_xml(&xml(
            "Microsoft-Windows-WER-SystemErrorReporting",
            1001,
            "<Data Name='param1'>0x00000164 (0x000000000000001b, 0xffff94092435a580, 0x0, 0x0)</Data>\
             <Data Name='param2'>C:\\WINDOWS\\Minidump\\a.dmp</Data>",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(e.time.timestamp_subsec_nanos(), 527_172_000);
        assert_eq!(e.record, 77);
        assert_eq!(
            e.detail,
            Detail::BugCheck {
                code: 0x164,
                params: [0x1b, 0xffff94092435a580, 0, 0],
                dump_path: Some("C:\\WINDOWS\\Minidump\\a.dmp".into()),
            }
        );
    }

    #[test]
    fn kernel_power_code_is_decimal_and_params_are_hex() {
        let e = parse_xml(&xml(
            "Microsoft-Windows-Kernel-Power",
            41,
            "<Data Name='BugcheckCode'>313</Data><Data Name='BugcheckParameter1'>0x1d</Data>\
             <Data Name='LongPowerButtonPressDetected'>true</Data>",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(
            e.detail,
            Detail::KernelPower {
                code: 0x139,
                params: [0x1d, 0, 0, 0],
                sleep_in_progress: false,
                power_button: true,
            }
        );
    }

    #[test]
    fn last_alive_uses_the_utc_half() {
        let t = parse_last_alive(
            "EA070C0004000A000E00060007007F03EA070C0004000A000D00060007007F03600900003C000000",
        )
        .unwrap();
        assert_eq!(t.to_rfc3339(), "2026-12-10T13:06:07.895+00:00");
        assert_eq!(parse_last_alive("EA07"), None);
        assert_eq!(parse_last_alive(&"ZZ".repeat(40)), None);
    }

    #[test]
    fn reads_disk_number() {
        let e = parse_xml(&xml("disk", 51, "<Data>\\Device\\Harddisk12\\DR2</Data>"));
        assert_eq!(
            e.unwrap().unwrap().detail,
            Detail::DiskError { disk: Some(12) }
        );
        assert_eq!(parse_disk("nope"), None);
    }

    #[test]
    fn hardware_faults_name_the_part() {
        for (id, part) in [
            (1, Part::Unknown),
            (17, Part::Device),
            (18, Part::Processor),
            (19, Part::Processor),
            (47, Part::Memory),
        ] {
            let e = parse_xml(&xml("Microsoft-Windows-WHEA-Logger", id, ""));
            assert_eq!(
                e.unwrap().unwrap().detail,
                Detail::HardwareError { part },
                "{id}"
            );
        }
        let old = serde_json::from_str::<Detail>(r#"{"type":"hardware_error"}"#).unwrap();
        assert_eq!(
            old,
            Detail::HardwareError {
                part: Part::Unknown
            }
        );
    }

    #[test]
    fn ignores_other_events_and_rejects_bad_codes() {
        assert!(parse_xml(&xml("Something", 1001, "")).unwrap().is_none());
        assert!(parse_xml(&xml(
            "Microsoft-Windows-WER-SystemErrorReporting",
            1001,
            "<Data Name='param1'>garbage</Data>"
        ))
        .is_err());
    }

    #[test]
    fn mangled_events_never_panic() {
        let seeds = [
            xml(
                "Microsoft-Windows-WER-SystemErrorReporting",
                1001,
                "<Data Name='param1'>0x1a (0x1, 0x2, 0x3, 0x4)</Data>",
            ),
            xml(
                "EventLog",
                6008,
                "<Binary>EA070C0004000A000E00060007007F03EA070C0004000A000D00060007007F03</Binary>",
            ),
            xml(
                "disk",
                51,
                "<Data>\\Device\\Harddisk99999999999999\\DR2</Data>",
            ),
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..30_000 {
            let mut bytes = seeds[round % seeds.len()].clone().into_bytes();
            for _ in 0..=next(6) {
                if bytes.is_empty() {
                    break;
                }
                let at = next(bytes.len());
                match next(3) {
                    0 => bytes[at] = next(256) as u8,
                    1 => drop(bytes.remove(at)),
                    _ => bytes.truncate(at.max(1)),
                }
            }
            let _ = parse_xml(&String::from_utf8_lossy(&bytes));
        }
    }
}
