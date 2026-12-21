pub mod handoff;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use collect::event::Event;
use collect::incident::{merge, Incident};
use collect::store::Store;
use collect::system::System;
use collect::{windows_source, Result};
use diagnose::{Context, Diagnosis};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Report {
    pub scanned_at: DateTime<Utc>,
    pub diagnosis: Diagnosis,
    pub incidents: Vec<Incident>,
    pub system: System,
    pub dumps_enabled: Option<bool>,
    pub history_problem: Option<String>,
    pub unreadable: usize,
}

pub fn default_db() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("Postmortem").join("history.db"))
}

fn with_history(path: &Path, new: &[Event]) -> Result<Vec<Event>> {
    let mut store = Store::open(path)?;
    store.add(new)?;
    store.events()
}

pub fn scan(db: Option<&Path>) -> Result<Report> {
    let scan = windows_source::scan()?;
    let mut history_problem = None;
    let events = match db {
        Some(path) => match with_history(path, &scan.events) {
            Ok(all) => all,
            Err(e) => {
                history_problem = Some(e.to_string());
                scan.events
            }
        },
        None => scan.events,
    };
    let incidents = merge(&events);
    let dumps_enabled = windows_source::dumps_enabled();
    let context = Context {
        dumps_enabled,
        system_disk: windows_source::system_disk(),
    };
    Ok(Report {
        scanned_at: Utc::now(),
        diagnosis: diagnose::diagnose(&incidents, &events, &context),
        incidents,
        system: windows_source::system(),
        dumps_enabled,
        history_problem,
        unreadable: scan.unreadable,
    })
}
