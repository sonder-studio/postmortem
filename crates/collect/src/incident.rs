use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

use crate::event::{plain, Detail, Event};

// Events this close together can describe the same restart.
const WINDOW: TimeDelta = TimeDelta::minutes(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    BlueScreen,
    PowerButton,
    DuringSleep,
    SuddenStop,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Incident {
    pub kind: Kind,
    pub restarted_at: DateTime<Utc>,
    pub last_alive: Option<DateTime<Utc>>,
    pub stop_code: Option<u32>,
    pub params: Option<[u64; 4]>,
    pub dump_path: Option<String>,
}

#[derive(Default)]
struct Group<'a> {
    power: Option<&'a Event>,
    check: Option<&'a Event>,
    shutdown: Option<&'a Event>,
}

impl<'a> Group<'a> {
    fn slot(&mut self, e: &Event) -> &mut Option<&'a Event> {
        match e.detail {
            Detail::KernelPower { .. } => &mut self.power,
            Detail::BugCheck { .. } => &mut self.check,
            Detail::UnexpectedShutdown { .. } => &mut self.shutdown,
            _ => unreachable!("merge only groups restart events"),
        }
    }

    fn time(&self) -> DateTime<Utc> {
        [self.power, self.check, self.shutdown]
            .into_iter()
            .flatten()
            .map(|e| e.time)
            .min()
            .expect("a group always holds an event")
    }

    fn accepts(&mut self, e: &Event) -> bool {
        if self.slot(e).is_some() {
            return false;
        }
        // Two different stop codes are two different crashes.
        match (&e.detail, self.power.map(|p| &p.detail)) {
            (Detail::BugCheck { code, .. }, Some(Detail::KernelPower { code: other, .. })) => {
                *other == 0 || plain(*code) == plain(*other)
            }
            _ => true,
        }
    }

    fn same_crash(&self, e: &Event) -> bool {
        matches!(
            (&e.detail, self.power.map(|p| &p.detail)),
            (
                Detail::BugCheck { code, params, .. },
                Some(Detail::KernelPower { code: other, params: same, .. }),
            ) if plain(*code) == plain(*other) && params == same
        )
    }

    fn finish(self) -> Incident {
        let restarted_at = self.time();
        let mut out = Incident {
            kind: Kind::SuddenStop,
            restarted_at,
            last_alive: None,
            stop_code: None,
            params: None,
            dump_path: None,
        };
        if let Some(Detail::UnexpectedShutdown { last_alive }) = self.shutdown.map(|e| &e.detail) {
            out.last_alive = *last_alive;
        }
        if let Some(Detail::KernelPower {
            code,
            params,
            sleep_in_progress,
            power_button,
        }) = self.power.map(|e| &e.detail)
        {
            if *code != 0 {
                out.kind = Kind::BlueScreen;
                out.stop_code = Some(*code);
                out.params = Some(*params);
            } else if *power_button {
                out.kind = Kind::PowerButton;
            } else if *sleep_in_progress {
                out.kind = Kind::DuringSleep;
            }
        }
        if let Some(Detail::BugCheck {
            code,
            params,
            dump_path,
        }) = self.check.map(|e| &e.detail)
        {
            out.kind = Kind::BlueScreen;
            out.stop_code = Some(*code);
            out.params = Some(*params);
            out.dump_path = dump_path.clone();
        }
        out
    }
}

pub fn merge(events: &[Event]) -> Vec<Incident> {
    // Kernel-Power 41 is written once per boot, so those events seed the groups.
    let mut sorted: Vec<&Event> = events
        .iter()
        .filter(|e| {
            matches!(
                e.detail,
                Detail::KernelPower { .. }
                    | Detail::BugCheck { .. }
                    | Detail::UnexpectedShutdown { .. }
            )
        })
        .collect();
    sorted.sort_by_key(|e| (!matches!(e.detail, Detail::KernelPower { .. }), e.time));

    let mut groups: Vec<Group> = Vec::new();
    for e in sorted {
        let seeds = matches!(e.detail, Detail::KernelPower { .. });
        // Saving a big dump can delay its report well past the window.
        let late = groups
            .iter_mut()
            .filter(|g| !seeds && g.power.is_some_and(|p| p.time <= e.time))
            .max_by_key(|g| g.power.map(|p| p.time))
            .filter(|g| g.check.is_none() && g.same_crash(e));
        if let Some(g) = late {
            g.check = Some(e);
            continue;
        }
        let nearest = groups
            .iter_mut()
            .filter(|_| !seeds)
            .map(|g| ((g.time() - e.time).abs(), g))
            .filter_map(|(gap, g)| (gap <= WINDOW && g.accepts(e)).then_some((gap, g)))
            .min_by_key(|(gap, _)| *gap);
        match nearest {
            Some((_, g)) => *g.slot(e) = Some(e),
            None => {
                let mut g = Group::default();
                *g.slot(e) = Some(e);
                groups.push(g);
            }
        }
    }

    let mut out: Vec<Incident> = groups.into_iter().map(Group::finish).collect();
    out.sort_by_key(|i| std::cmp::Reverse(i.restarted_at));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }
    fn power(secs: i64, code: u32) -> Event {
        Event {
            time: at(secs),
            record: 0,
            detail: Detail::KernelPower {
                code,
                params: [0; 4],
                sleep_in_progress: false,
                power_button: false,
            },
        }
    }
    fn check(secs: i64, code: u32) -> Event {
        Event {
            time: at(secs),
            record: 0,
            detail: Detail::BugCheck {
                code,
                params: [1, 2, 3, 4],
                dump_path: Some("x.dmp".into()),
            },
        }
    }
    fn shutdown(secs: i64) -> Event {
        Event {
            time: at(secs),
            record: 0,
            detail: Detail::UnexpectedShutdown {
                last_alive: Some(at(secs - 600)),
            },
        }
    }

    #[test]
    fn three_events_are_one_blue_screen() {
        let got = merge(&[shutdown(8), check(8, 0x139), power(0, 0x139)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, Kind::BlueScreen);
        assert_eq!(got[0].stop_code, Some(0x139));
        assert_eq!(got[0].params, Some([1, 2, 3, 4]));
        assert_eq!(got[0].last_alive, Some(at(-592)));
    }

    #[test]
    fn no_stop_code_is_a_sudden_stop() {
        let got = merge(&[power(0, 0), shutdown(9)]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].kind, Kind::SuddenStop);
    }

    #[test]
    fn crash_loop_keeps_each_restart() {
        let got = merge(&[
            power(0, 0x1a),
            check(8, 0x1a),
            shutdown(9),
            power(90, 0x3b),
            check(98, 0x3b),
            shutdown(99),
        ]);
        assert_eq!(
            got.iter().map(|i| i.stop_code).collect::<Vec<_>>(),
            [Some(0x3b), Some(0x1a)]
        );
        assert!(got.iter().all(|i| i.last_alive.is_some()));
    }

    #[test]
    fn different_codes_never_merge() {
        assert_eq!(merge(&[power(0, 0x1a), check(5, 0x3b)]).len(), 2);
    }

    #[test]
    fn flagged_codes_merge() {
        assert_eq!(merge(&[power(0, 0x7e), check(5, 0x1000_007e)]).len(), 1);
    }

    #[test]
    fn a_late_report_joins_its_own_crash_only() {
        let mut first = power(0, 0x1a);
        if let Detail::KernelPower { params, .. } = &mut first.detail {
            *params = [1, 2, 3, 4];
        }
        let got = merge(&[first.clone(), check(1200, 0x1a)]);
        assert_eq!((got.len(), got[0].restarted_at), (1, at(0)));
        assert!(got[0].dump_path.is_some());
        assert_eq!(
            merge(&[first.clone(), power(600, 0), check(1200, 0x1a)]).len(),
            3
        );
        assert_eq!(merge(&[first, check(1200, 0x3b)]).len(), 2);
    }

    #[test]
    fn works_when_kernel_power_is_missing() {
        let got = merge(&[check(0, 0xbe), shutdown(1), shutdown(4000)]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].kind, Kind::SuddenStop);
        assert_eq!(got[1].kind, Kind::BlueScreen);
    }

    #[test]
    fn power_button_is_reported() {
        let mut e = power(0, 0);
        if let Detail::KernelPower { power_button, .. } = &mut e.detail {
            *power_button = true;
        }
        assert_eq!(merge(&[e])[0].kind, Kind::PowerButton);
    }
}
