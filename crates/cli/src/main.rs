use std::path::PathBuf;
use std::process::ExitCode;

use chrono::{DateTime, Local, Utc};
use collect::incident::{Incident, Kind};
use collect::Result;
use diagnose::{Confidence, Diagnosis};

const HELP: &str = "\
Finds crashes and unexpected restarts on this PC.

Usage: postmortem [options]

  --json        Print JSON instead of text
  --handoff     Print a prompt to paste into an AI chat
  --library     Print every known stop code as JSON
  --explain <code>
                Explain a stop code, such as 0x139
  --db <file>   Where to keep crash history
                (default: %LOCALAPPDATA%\\Postmortem\\history.db)
  --no-save     Read the event log without keeping history
  -h, --help    Show this help";

struct Args {
    json: bool,
    handoff: bool,
    save: bool,
    db: Option<PathBuf>,
}

fn main() -> ExitCode {
    let mut args = Args {
        json: false,
        handoff: false,
        save: true,
        db: None,
    };
    let mut it = std::env::args_os().skip(1);
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--json") => args.json = true,
            Some("--library") => {
                println!(
                    "{}",
                    serde_json::to_string(&knowledge::all()).expect("plain data")
                );
                return ExitCode::SUCCESS;
            }
            Some("--handoff") => args.handoff = true,
            Some("--explain") => {
                let text = it.next().unwrap_or_default();
                let text = text.to_string_lossy();
                let hex = text.trim_start_matches("0x").trim_start_matches("0X");
                return match u32::from_str_radix(hex, 16) {
                    Ok(code) => {
                        explain(code);
                        ExitCode::SUCCESS
                    }
                    Err(_) => usage("--explain needs a code such as 0x139"),
                };
            }
            Some("--no-save") => args.save = false,
            Some("--db") => match it.next() {
                Some(p) => args.db = Some(p.into()),
                None => return usage("--db needs a file"),
            },
            Some("-h" | "--help") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            _ => return usage(&format!("unknown option: {}", a.to_string_lossy())),
        }
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("error: {problem}\n\n{HELP}");
    ExitCode::from(2)
}

fn run(args: Args) -> Result<()> {
    let db = match (args.save, args.db) {
        (false, _) => None,
        (true, Some(path)) => Some(path),
        (true, None) => Some(engine::default_db()?),
    };
    let report = engine::scan(db.as_deref())?;
    if let Some(problem) = &report.history_problem {
        eprintln!("warning: history not saved: {problem}");
    }
    if report.unreadable > 0 {
        eprintln!("warning: {} event(s) could not be read", report.unreadable);
    }
    if args.handoff {
        print!("{}", engine::handoff::write(&report));
    } else if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_diagnosis(&report.diagnosis);
        print(&report.incidents, report.dumps_enabled);
    }
    Ok(())
}

fn explain(code: u32) {
    let x = knowledge::explain(code);
    println!(
        "0x{code:X} {}\n{}: {}",
        x.name.unwrap_or("(unknown code)"),
        x.area,
        x.summary
    );
    println!("\nWhat to do");
    for (n, (title, detail)) in x.steps.iter().enumerate() {
        println!("  {}. {title}: {detail}", n + 1);
    }
    if let Some(url) = x.docs {
        println!("\nMore: {url}");
    }
}

fn print_diagnosis(d: &Diagnosis) {
    let confidence = match d.confidence {
        Confidence::High => "high confidence",
        Confidence::Medium => "medium confidence",
        Confidence::NotSure => "not sure yet",
        Confidence::NoCrashes => "nothing to diagnose",
    };
    println!("{} {}\n({confidence})", d.headline, d.detail);
    for (title, lines) in [
        ("Points to this", &d.supports),
        ("Points away", &d.against),
        ("Checked and set aside", &d.set_aside),
        ("Still missing", &d.missing),
    ] {
        if !lines.is_empty() {
            println!("\n{title}");
            lines.iter().for_each(|l| println!("  - {l}"));
        }
    }
    if !d.steps.is_empty() {
        println!("\nWhat to do");
        for (n, s) in d.steps.iter().enumerate() {
            println!("  {}. {}: {}", n + 1, s.title, s.detail);
        }
    }
    println!();
}

fn print(incidents: &[Incident], dumps_enabled: Option<bool>) {
    let blue = incidents
        .iter()
        .filter(|i| i.kind == Kind::BlueScreen)
        .count();
    println!(
        "{blue} blue screen(s), {} other unexpected restart(s)\n",
        incidents.len() - blue
    );

    for i in incidents {
        println!("{}  {}", local(i.restarted_at), describe(i));
        if let Some(t) = i.last_alive {
            println!("{:18}last known running {}", "", local(t));
        }
        if let Some(p) = &i.dump_path {
            println!("{:18}dump {p} ({})", "", dump_state(p));
        }
    }

    if dumps_enabled == Some(false) {
        println!(
            "\nCrash dumps are turned off, so Windows won't save details of the next blue screen."
        );
    }
}

fn describe(i: &Incident) -> String {
    match i.kind {
        Kind::BlueScreen => {
            let code = i.stop_code.unwrap_or(0);
            format!(
                "Blue screen 0x{code:X} {}",
                knowledge::name(code).unwrap_or("(unknown code)")
            )
        }
        Kind::PowerButton => "Power button held down, the PC may have frozen".into(),
        Kind::DuringSleep => "Went down while entering or leaving sleep".into(),
        Kind::SuddenStop => "Sudden stop: power loss, freeze or reset".into(),
    }
}

fn dump_state(path: &str) -> &'static str {
    match std::fs::metadata(path) {
        Ok(_) => "saved",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "no longer there",
        Err(_) => "can't check without admin",
    }
}

fn local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
}
