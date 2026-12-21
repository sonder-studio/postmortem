use std::collections::BTreeMap;
use std::fmt::Write;

use collect::incident::Kind;
use diagnose::Confidence;

use crate::Report;

const RULES: &str = "\
You are helping someone fix a Windows PC that keeps crashing. They may not be \
technical. A crash tool on their PC collected the facts below.

How to help:
1. Start by asking what they have already tried, and what changed before the crashes began (drivers, updates, new parts, BIOS settings).
2. Give one step at a time. Say what to click or type, what they should see, and wait for their reply.
3. Start with steps that are free, safe and easy to undo. Suggest buying a part only after a test points to it.
4. Before anything risky (BIOS changes, repairs to the drive, reinstalling Windows), explain the risk, how to undo it, and have them back up their files.
5. Treat the tool's verdict as a lead, not a fact. Say so if you disagree, and why.
6. Don't suggest registry cleaners, \"driver updater\" apps or downloads from unofficial sites.
7. Never blame ntoskrnl.exe just because it appears in a crash. It is usually where the damage was noticed.
8. If you aren't sure, say so and suggest the test that would settle it.
";

pub fn write(report: &Report) -> String {
    let Report {
        diagnosis: d,
        incidents,
        system,
        ..
    } = report;
    let mut o = String::from(RULES);
    let w = &mut o;

    section(w, "The PC");
    let unknown = || "unknown".to_string();
    for (label, value) in [
        ("Windows", &system.windows),
        ("Processor", &system.processor),
        ("Motherboard", &system.board),
        ("BIOS", &system.bios),
        ("Memory", &system.memory_gb.map(|g| format!("{g} GB"))),
    ] {
        let _ = writeln!(w, "- {label}: {}", value.clone().unwrap_or_else(unknown));
    }
    for g in &system.graphics {
        let _ = writeln!(w, "- Graphics: {g}");
    }

    section(w, "What the tool concluded");
    let confidence = match d.confidence {
        Confidence::High => "high",
        Confidence::Medium => "medium",
        Confidence::NotSure => "low, no clear cause",
        Confidence::NoCrashes => "no crashes found",
    };
    let _ = writeln!(w, "{} {}\nConfidence: {confidence}", d.headline, d.detail);
    for (title, lines) in [
        ("Points to this", &d.supports),
        ("Points away from it", &d.against),
        ("Checked and set aside", &d.set_aside),
        ("Not known yet", &d.missing),
    ] {
        list(w, title, lines.iter().map(String::as_str));
    }

    section(w, "Crash history (UTC, newest first)");
    for i in incidents {
        let when = i.restarted_at.format("%Y-%m-%d %H:%M");
        let what = match (i.kind, i.stop_code) {
            (_, Some(code)) => {
                let mut s = format!(
                    "blue screen 0x{code:X} {}",
                    knowledge::name(code).unwrap_or("unknown")
                );
                if let Some(p) = i.params {
                    let _ = write!(s, " ({:#x}, {:#x}, {:#x}, {:#x})", p[0], p[1], p[2], p[3]);
                }
                s
            }
            (Kind::PowerButton, _) => "power button held down, possible freeze".into(),
            (Kind::DuringSleep, _) => "went down around sleep".into(),
            _ => "sudden stop, no error code (power loss, freeze or reset)".into(),
        };
        let _ = writeln!(w, "- {when}: {what}");
    }

    let codes: BTreeMap<u32, ()> = incidents
        .iter()
        .filter_map(|i| i.stop_code)
        .map(|c| (c, ()))
        .collect();
    if !codes.is_empty() {
        section(w, "What those codes mean");
        for code in codes.into_keys() {
            let x = knowledge::explain(code);
            let _ = writeln!(
                w,
                "- 0x{code:X} {}: {}",
                x.name.unwrap_or("unknown"),
                x.summary
            );
            if let Some(url) = x.docs {
                let _ = writeln!(w, "  {url}");
            }
        }
    }

    if !d.steps.is_empty() {
        section(w, "Steps the tool suggested, in order");
        for (n, s) in d.steps.iter().enumerate() {
            let done = if s.verified { " (already done)" } else { "" };
            let _ = writeln!(w, "{}. {}{done}: {}", n + 1, s.title, s.detail);
        }
    }
    let _ = writeln!(w, "\nBegin with your first question.");
    o
}

fn section(w: &mut String, title: &str) {
    let _ = writeln!(w, "\n## {title}\n");
}

fn list<'a>(w: &mut String, title: &str, lines: impl Iterator<Item = &'a str>) {
    let mut lines = lines.peekable();
    if lines.peek().is_some() {
        let _ = writeln!(w, "\n{title}:");
        lines.for_each(|l| {
            let _ = writeln!(w, "- {l}");
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use collect::incident::Incident;
    use collect::system::System;

    #[test]
    fn has_the_facts_but_no_personal_paths() {
        let incident = Incident {
            kind: Kind::BlueScreen,
            restarted_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            last_alive: None,
            stop_code: Some(0x139),
            params: Some([0x1d, 0, 0, 0]),
            dump_path: Some(r"C:\Users\SecretName\crash.dmp".into()),
        };
        let incidents = vec![incident];
        let text = write(&Report {
            scanned_at: Default::default(),
            diagnosis: diagnose::diagnose(&incidents, &[], &Default::default()),
            incidents,
            system: System {
                memory_gb: Some(32),
                ..Default::default()
            },
            dumps_enabled: None,
            history_problem: None,
            unreadable: 0,
        });
        assert!(text.contains("0x139 KERNEL_SECURITY_CHECK_FAILURE (0x1d, 0x0, 0x0, 0x0)"));
        assert!(text.contains("- Memory: 32 GB") && text.contains("- BIOS: unknown"));
        assert!(!text.contains("SecretName"));
    }
}
