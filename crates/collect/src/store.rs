use std::path::Path;

use rusqlite::{params, Connection};

use crate::event::{Detail, Event};
use crate::Result;

// Windows overwrites old log entries, so keep them all here.
pub struct Store(Connection);

const VERSION: i64 = 1;

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        match Self::try_open(path) {
            Err(e) if is_damaged(&e) => {
                let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%3f");
                std::fs::rename(path, path.with_extension(format!("damaged-{stamp}.db")))?;
                Self::try_open(path)
            }
            other => other,
        }
    }

    fn try_open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        let health: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if health != "ok" {
            return Err(Box::new(Damaged));
        }
        Self::init(db)
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        self.0
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> Result<Self> {
        // Version 0 merged events that happened at the same instant.
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            db.execute_batch("DROP TABLE IF EXISTS events; PRAGMA user_version = 1;")?;
        } else if version > VERSION {
            return Err("history was saved by a newer version of Postmortem".into());
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                time_us INTEGER NOT NULL,
                record  INTEGER NOT NULL,
                kind    TEXT    NOT NULL,
                detail  TEXT    NOT NULL,
                PRIMARY KEY (time_us, record, kind)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Self(db))
    }

    pub fn add(&mut self, events: &[Event]) -> Result<usize> {
        let tx = self.0.transaction()?;
        let mut new = 0;
        for e in events {
            new += tx.execute(
                "INSERT INTO events (time_us, record, kind, detail) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (time_us, record, kind) DO UPDATE SET detail = excluded.detail
                 WHERE detail != excluded.detail",
                params![
                    e.time.timestamp_micros(),
                    e.record,
                    e.detail.kind(),
                    serde_json::to_string(&e.detail)?
                ],
            )?;
        }
        tx.commit()?;
        Ok(new)
    }

    pub fn events(&self) -> Result<Vec<Event>> {
        let mut q = self
            .0
            .prepare("SELECT time_us, record, detail FROM events ORDER BY time_us, record")?;
        let rows = q.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (us, record, detail) = row?;
            // One bad row shouldn't cost the user their whole history.
            let time = chrono::DateTime::from_timestamp_micros(us);
            if let (Some(time), Ok(detail)) = (time, serde_json::from_str::<Detail>(&detail)) {
                out.push(Event {
                    time,
                    record,
                    detail,
                });
            }
        }
        Ok(out)
    }
}

#[derive(Debug)]
struct Damaged;

impl std::fmt::Display for Damaged {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the history file is damaged")
    }
}

impl std::error::Error for Damaged {}

fn is_damaged(e: &crate::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    e.is::<Damaged>()
        || e.downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code())
            .is_some_and(|c| matches!(c, DatabaseCorrupt | NotADatabase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescanning_adds_nothing_and_values_survive() {
        let e = Event {
            record: 5,
            time: chrono::DateTime::from_timestamp_micros(1_800_000_000_123_456).unwrap(),
            detail: Detail::BugCheck {
                code: 0x1a,
                params: [u64::MAX, 0, 1, 2],
                dump_path: None,
            },
        };
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.add(std::slice::from_ref(&e)).unwrap(), 1);
        assert_eq!(s.add(std::slice::from_ref(&e)).unwrap(), 0);
        let twin = Event {
            record: 6,
            ..e.clone()
        };
        assert_eq!(
            s.add(std::slice::from_ref(&twin)).unwrap(),
            1,
            "same instant, other entry"
        );
        assert_eq!(s.events().unwrap(), [e, twin]);
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("postmortem-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn damaged_file_is_kept_and_replaced() {
        let dir = temp("damaged");
        let path = dir.join("history.db");
        std::fs::write(
            &path,
            b"this is not a database, not even close to one......",
        )
        .unwrap();
        let s = Store::open(&path).unwrap();
        s.set_setting("theme", "dark").unwrap();
        drop(s);
        assert_eq!(
            Store::open(&path).unwrap().setting("theme").as_deref(),
            Some("dark")
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "old file kept");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn newer_file_is_left_alone() {
        let dir = temp("newer");
        let path = dir.join("history.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 99")
            .unwrap();
        assert!(Store::open(&path).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_rescan_fills_in_what_an_older_version_missed() {
        use crate::event::Part;
        let e = Event {
            time: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            record: 1,
            detail: Detail::HardwareError { part: Part::Device },
        };
        let mut s = Store::in_memory().unwrap();
        s.0.execute(
            "INSERT INTO events VALUES (1800000000000000, 1, 'hardware_error', '{\"type\":\"hardware_error\"}')",
            [],
        )
        .unwrap();
        s.add(std::slice::from_ref(&e)).unwrap();
        assert_eq!(s.events().unwrap(), [e]);
    }

    #[test]
    fn one_bad_row_does_not_lose_the_rest() {
        let mut s = Store::in_memory().unwrap();
        let good = Event {
            time: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            record: 1,
            detail: Detail::GpuError,
        };
        s.add(std::slice::from_ref(&good)).unwrap();
        s.0.execute("INSERT INTO events VALUES (5, 2, 'x', '{broken')", [])
            .unwrap();
        assert_eq!(s.events().unwrap(), [good]);
    }
}
