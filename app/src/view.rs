use std::fmt::Write;
use std::rc::Rc;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, Timelike, Utc};
use collect::incident::{Incident, Kind};
use diagnose::{Action, Confidence, Step};
use engine::Report;
use knowledge::Explanation;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{App, Cause, CodeDetail, CodeRow, Crash, Data, Day, Finding, Fit, Fix, Hour};

const MAX_POINTS: i64 = 12;

fn list<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

fn hex(code: u32) -> SharedString {
    format!("{code:X}").into()
}

fn local(t: DateTime<Utc>, format: &str) -> String {
    t.with_timezone(&Local).format(format).to_string()
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub fn show(ui: &App, report: &Report, done: &[String]) {
    let data = ui.global::<Data>();
    let d = &report.diagnosis;
    let total = report.incidents.len();

    data.set_headline(d.headline.as_str().into());
    data.set_detail(d.detail.as_str().into());
    data.set_confidence(
        match d.confidence {
            Confidence::High => "Very sure",
            Confidence::Medium => "Fairly sure",
            Confidence::NotSure => "Not sure yet",
            Confidence::NoCrashes => "All clear",
        }
        .into(),
    );
    data.set_matching(d.matching as i32);
    data.set_blue_count(d.blue_screens as i32);
    data.set_stop_count((total - d.blue_screens) as i32);
    data.set_total(total as i32);

    let bars = bars(&report.incidents, Local::now().date_naive());
    data.set_tallest(
        bars.days
            .iter()
            .map(|d| d.blue.max(d.stops))
            .max()
            .unwrap_or(1)
            .max(1),
    );
    data.set_per_bar(bars.per_bar);
    data.set_days(list(bars.days));

    data.set_causes(list(causes(&report.incidents)));
    data.set_fits(list(fits(report)));
    let clock = clock(&report.incidents);
    data.set_wave(list(clock.wave));
    data.set_hours_most(clock.most);
    data.set_hours_note(clock.note);
    data.set_hours(list(clock.hours));
    data.set_latest(list(report.incidents.iter().take(5).map(crash).collect()));
    data.set_crashes(list(report.incidents.iter().map(crash).collect()));
    data.set_since(
        report
            .incidents
            .last()
            .map(|i| {
                format!(
                    "{total} since {}",
                    since(
                        i.restarted_at.with_timezone(&Local).date_naive(),
                        Local::now().date_naive()
                    )
                )
            })
            .unwrap_or_default()
            .into(),
    );
    if data.get_crash_at() >= total as i32 {
        data.set_crash_at(0);
    }

    let finding = |tone, tag: &str, text: &String| Finding {
        tone,
        text: text.as_str().into(),
        tag: tag.into(),
    };
    data.set_findings(list(
        d.supports
            .iter()
            .map(|t| finding(0, "Points to this", t))
            .chain(d.against.iter().map(|t| finding(1, "Points away", t)))
            .chain(d.missing.iter().map(|t| finding(1, "Still missing", t)))
            .collect(),
    ));
    data.set_set_aside(list(
        d.set_aside.iter().map(|t| t.as_str().into()).collect(),
    ));
    data.set_handoff(engine::handoff::write(report).into());
    show_fixes(ui, &d.steps, done, "");
}

pub fn show_fixes(ui: &App, steps: &[Step], done: &[String], note: &str) {
    let data = ui.global::<Data>();
    let is_done = |s: &Step| s.verified || done.contains(&s.title);
    data.set_fixes_done(steps.iter().filter(|s| is_done(s)).count() as i32);
    let open = data.get_fix_open();
    data.set_fixes(list(
        steps
            .iter()
            .enumerate()
            .map(|(n, s)| Fix {
                title: s.title.as_str().into(),
                detail: s.detail.as_str().into(),
                guide: list(s.guide.iter().map(|g| g.as_str().into()).collect()),
                button: match s.action {
                    Some(Action::EnableDumps) => "Turn on",
                    Some(Action::OpenMemoryTest) => "Open test",
                    None => "",
                }
                .into(),
                note: if n as i32 == open {
                    note.into()
                } else {
                    SharedString::new()
                },
                done: is_done(s),
                verified: s.verified,
            })
            .collect(),
    ));
}

pub fn next_fix(steps: &[Step], done: &[String]) -> i32 {
    steps
        .iter()
        .position(|s| !s.verified && !done.contains(&s.title))
        .map_or(-1, |n| n as i32)
}

fn since(day: NaiveDate, today: NaiveDate) -> String {
    let format = if day.year() == today.year() {
        "%-d %B"
    } else {
        "%-d %B %Y"
    };
    day.format(format).to_string()
}

fn crash(i: &Incident) -> Crash {
    let label = match i.kind {
        Kind::BlueScreen => "Blue screen",
        Kind::PowerButton => "Held power button",
        Kind::DuringSleep => "Went down in sleep",
        Kind::SuddenStop => "Sudden stop",
    };
    let known = i.stop_code.map(knowledge::explain);
    let area = known.as_ref().map_or(label, |k| k.area);
    Crash {
        title: area.into(),
        when: local(i.restarted_at, "%-d %b, %H:%M").into(),
        ago: ago(
            i.restarted_at.with_timezone(&Local).date_naive(),
            Local::now().date_naive(),
        ),
        day: local(i.restarted_at, "%-d %b").into(),
        time: local(i.restarted_at, "%H:%M").into(),
        month: local(i.restarted_at, "%B %Y").into(),
        gap: i
            .last_alive
            .map_or_else(SharedString::new, |t| quiet(i.restarted_at - t)),
        steps: match (&known, i.kind) {
            (Some(k), _) => tries(&k.steps),
            (None, Kind::SuddenStop) => tries(&NO_CODE),
            _ => list(vec![]),
        },
        long_when: local(i.restarted_at, "%A, %-d %B").into(),
        blue: i.stop_code.is_some(),
        code: i.stop_code.map(hex).unwrap_or_default(),
        name: known
            .as_ref()
            .map_or("", |k| k.name.unwrap_or("Unknown code"))
            .into(),
        summary: known
            .as_ref()
            .map_or(
                match i.kind {
                    Kind::PowerButton => "The power button was held until the PC switched off. That usually means it had frozen.",
                    Kind::DuringSleep => "The PC went down while going to sleep or waking up. Windows had no time to record why.",
                    _ => "The PC lost power, froze or was reset. Windows had no time to record why.",
                },
                |k| k.summary,
            )
            .into(),
        last_alive: i
            .last_alive
            .map_or("Unknown".into(), |t| local(t, "%H:%M").into()),
        back_on: local(i.restarted_at, "%H:%M").into(),
        area: area.into(),
        docs: known.and_then(|k| k.docs).unwrap_or_default().into(),
    }
}

const MAX_CAUSES: usize = 5;

const NO_CODE: [(&str, &str); 3] = [
    (
        "Check what else lost power",
        "If the lights or your monitor went off too, it was the mains and not the PC.",
    ),
    (
        "Check the heat",
        "A PC that gets too hot can switch off without warning. Clear the dust and make sure every fan spins.",
    ),
    (
        "Check the power cables",
        "Turn the PC off at the wall first, then push the plugs in firmly at both ends.",
    ),
];

fn tries(steps: &[(&str, &str)]) -> ModelRc<Finding> {
    list(
        steps
            .iter()
            .map(|(title, detail)| Finding {
                tone: 0,
                text: (*title).into(),
                tag: (*detail).into(),
            })
            .collect(),
    )
}

fn quiet(gap: TimeDelta) -> SharedString {
    match gap.num_minutes() {
        ..=1 => "quiet for about a minute".into(),
        n @ 2..=119 => format!("quiet for up to {n} min").into(),
        n @ 120..=2879 => format!("quiet for up to {} hours", n / 60 + 1).into(),
        n => format!("quiet for up to {} days", n / 1440 + 1).into(),
    }
}

fn ago(then: NaiveDate, today: NaiveDate) -> SharedString {
    match (today - then).num_days() {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        n @ 2..=13 => format!("{n} days ago").into(),
        n @ 14..=59 => format!("{} weeks ago", n / 7).into(),
        n @ 60..=729 => format!("{} months ago", n / 30).into(),
        n => format!("{} years ago", n / 365).into(),
    }
}

fn causes(incidents: &[Incident]) -> Vec<Cause> {
    let mut out: Vec<Cause> = Vec::new();
    for (n, i) in incidents.iter().enumerate() {
        let c = crash(i);
        match out.iter_mut().find(|x| x.name == c.title) {
            Some(x) => x.count += 1,
            None => out.push(Cause {
                name: c.title,
                count: 1,
                share: 0.,
                blue: c.blue,
                crash: n as i32,
            }),
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.count));
    if out.len() > MAX_CAUSES {
        let rest = out.split_off(MAX_CAUSES - 1);
        out.push(Cause {
            name: "Everything else".into(),
            count: rest.iter().map(|c| c.count).sum(),
            ..rest[0].clone()
        });
    }
    let all = incidents.len().max(1) as f32;
    for c in &mut out {
        c.share = c.count as f32 / all;
    }
    out
}

const TICKS: usize = 72;

struct Clock {
    hours: Vec<Hour>,
    wave: Vec<f32>,
    most: i32,
    note: SharedString,
}

fn clock(incidents: &[Incident]) -> Clock {
    let mut hours: Vec<Hour> = (0..24)
        .map(|h| Hour {
            count: 0,
            name: format!("{h:02}").into(),
            caption: "".into(),
            crash: -1,
        })
        .collect();
    let mut wave = vec![0f32; TICKS];
    let mut parts = [0i32; 4];
    for (n, i) in incidents.iter().enumerate() {
        let down = i.last_alive.unwrap_or(i.restarted_at).with_timezone(&Local);
        parts[down.hour() as usize / 6] += 1;
        let minute = (down.hour() * 60 + down.minute()) as i32;
        for (h, hour) in hours.iter_mut().enumerate() {
            let away = (h as i32 * 60 + 30 - minute).abs();
            if away.min(1440 - away) <= 60 {
                hour.count += 1;
                if hour.crash < 0 {
                    hour.crash = n as i32;
                }
            }
        }
        let at = minute as f32 / 1440. * TICKS as f32;
        for (t, level) in wave.iter_mut().enumerate() {
            let away = (t as f32 + 0.5 - at).abs();
            let away = away.min(TICKS as f32 - away);
            *level += (-(away / 2.4).powi(2)).exp();
        }
    }
    let top = wave.iter().copied().fold(0f32, f32::max);
    if top > 0. {
        wave.iter_mut().for_each(|l| *l /= top);
    }
    for h in &mut hours {
        h.caption = match h.count {
            0 => "no crashes around then".into(),
            1 => "1 crash around then".into(),
            n => format!("{n} crashes around then").into(),
        };
    }
    let total = incidents.len() as i32;
    let (part, most) = [
        "at night",
        "in the morning",
        "in the afternoon",
        "in the evening",
    ]
    .into_iter()
    .zip(parts)
    .max_by_key(|(_, n)| *n)
    .unwrap_or_default();
    let clear = total >= 4 && most * 2 > total;
    Clock {
        hours,
        wave,
        most: if clear { most } else { 0 },
        note: if clear { part } else { "No clear pattern" }.into(),
    }
}

const MAX_FITS: usize = 60;

fn fits(report: &Report) -> Vec<Fit> {
    let mut out: Vec<Fit> = report
        .incidents
        .iter()
        .enumerate()
        .filter_map(|(n, i)| {
            let code = i.stop_code?;
            Some(Fit {
                code: hex(code),
                when: local(i.restarted_at, "%-d %b, %H:%M").into(),
                fits: report.diagnosis.fits(i),
                crash: n as i32,
            })
        })
        .take(MAX_FITS)
        .collect();
    out.sort_by_key(|f| !f.fits);
    out
}

struct Bars {
    days: Vec<Day>,
    per_bar: SharedString,
}

fn bars(incidents: &[Incident], today: NaiveDate) -> Bars {
    let day_of = |i: &Incident| i.restarted_at.with_timezone(&Local).date_naive();
    let month_ago = today - TimeDelta::days(29);
    let start = incidents
        .iter()
        .map(day_of)
        .min()
        .and_then(|d| d.checked_sub_signed(TimeDelta::days(3)))
        .map_or(month_ago, |d| d.min(month_ago));
    let span = (today - start).num_days() + 1;
    let step = (span + MAX_POINTS - 1) / MAX_POINTS;
    let count = (span + step - 1) / step;
    // Bars end on today, so the newest one is never cut short.
    let first = today - TimeDelta::days(count * step - 1);

    let mut days = vec![
        Day {
            crash: -1,
            ..Default::default()
        };
        count as usize
    ];
    for (n, i) in incidents.iter().enumerate() {
        // A clock set wrong can put a crash in the future. Count it as today.
        let at = ((day_of(i) - first).num_days() / step).clamp(0, count - 1) as usize;
        if i.kind == Kind::BlueScreen {
            days[at].blue += 1;
        } else {
            days[at].stops += 1;
        }
        if days[at].crash < 0 {
            days[at].crash = n as i32;
        }
    }
    let day = |d: NaiveDate| d.format("%-d %b").to_string();
    for (n, d) in days.iter_mut().enumerate() {
        let from = first + TimeDelta::days(n as i64 * step);
        let to = from + TimeDelta::days(step - 1);
        let what = match (d.blue as usize, d.stops as usize) {
            (0, 0) => "no crashes".into(),
            (b, 0) => plural(b, "blue screen"),
            (0, s) => plural(s, "sudden stop"),
            (b, s) => format!(
                "{} and {}",
                plural(b, "blue screen"),
                plural(s, "sudden stop")
            ),
        };
        d.caption = format!("{} to {}: {what}", day(from), day(to)).into();
        d.label = if n as i64 == count - 1 {
            "Now".into()
        } else {
            day(from).into()
        };
    }
    Bars {
        days,
        per_bar: format!("Every {step} days. Click a point to open its crash.").into(),
    }
}

pub fn trace(days: ModelRc<Day>, which: i32, width: f32, height: f32, top: i32) -> SharedString {
    use slint::Model;
    let last = days.row_count().saturating_sub(1).max(1) as f32;
    let mut out = String::new();
    for (n, d) in days.iter().enumerate() {
        let value = if which == 1 { d.stops } else { d.blue } as f32;
        let x = n as f32 / last * width;
        let y = height - 6. - (height - 22.) * value / top.max(1) as f32;
        let _ = write!(out, "{}{x:.2} {y:.2}", if n == 0 { "M" } else { "L" });
    }
    if which == 2 && !out.is_empty() {
        let _ = write!(out, "L{width} {height}L0 {height}Z");
    }
    out.into()
}

pub fn words(text: &str) -> ModelRc<SharedString> {
    list(text.split_whitespace().map(Into::into).collect())
}

pub fn show_codes(ui: &App, codes: &[Explanation], query: &str) {
    let query: String = query.trim().to_lowercase().replace([' ', '-'], "_");
    let rows: Vec<CodeRow> = codes
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            query.is_empty()
                || format!("0x{:x}", c.code).contains(&query)
                || format!("0x{:08x}", c.code) == query
                || c.area.to_lowercase().replace(' ', "_").contains(&query)
                || c.name.is_some_and(|n| n.to_lowercase().contains(&query))
        })
        .map(|(n, c)| CodeRow {
            area: c.area.into(),
            code: hex(c.code),
            name: c.name.unwrap_or("Unknown code").into(),
            index: n as i32,
        })
        .collect();
    let data = ui.global::<Data>();
    data.set_codes_found(rows.len() as i32);
    data.set_codes(list(rows));
}

pub fn show_code(ui: &App, codes: &[Explanation], index: usize) {
    let Some(c) = codes.get(index) else { return };
    ui.global::<Data>().set_code(CodeDetail {
        code: hex(c.code),
        name: c.name.unwrap_or("Unknown code").into(),
        area: c.area.into(),
        sub: if c.specific {
            "About this exact code"
        } else {
            "Shared by similar codes"
        }
        .into(),
        summary: c.summary.into(),
        steps: tries(&c.steps),
        docs: c.docs.as_deref().unwrap_or_default().into(),
        index: index as i32,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: &str, kind: Kind) -> Incident {
        let noon = format!("{day}T12:00:00Z").parse().unwrap();
        Incident {
            kind,
            restarted_at: noon,
            last_alive: None,
            stop_code: None,
            params: None,
            dump_path: None,
        }
    }

    #[test]
    fn an_older_year_is_named() {
        let day = |s: &str| s.parse::<NaiveDate>().unwrap();
        let today = day("2026-12-21");
        assert_eq!(since(day("2026-03-03"), today), "3 March");
        assert_eq!(since(day("2024-03-03"), today), "3 March 2024");
    }

    #[test]
    fn every_crash_lands_on_a_bar() {
        let today: NaiveDate = "2026-12-21".parse().unwrap();
        let cases = [
            vec![],
            vec![
                at("2026-12-20", Kind::BlueScreen),
                at("2026-12-20", Kind::SuddenStop),
            ],
            // Years of history, and a clock that was once set wrong.
            vec![
                at("2031-01-01", Kind::SuddenStop),
                at("2009-01-01", Kind::BlueScreen),
            ],
        ];
        for c in cases {
            let b = bars(&c, today);
            assert!(
                (8..=MAX_POINTS as usize).contains(&b.days.len()),
                "{}",
                b.days.len()
            );
            let shown: i32 = b.days.iter().map(|d| d.blue + d.stops).sum();
            assert_eq!(shown as usize, c.len());
            let day = clock(&c);
            assert!(day.wave.iter().all(|l| (0. ..=1.).contains(l)));
            for n in 0..c.len() as i32 {
                assert!(day.hours.iter().any(|h| h.count > 0 && h.crash <= n));
            }
            let near: i32 = day.hours.iter().map(|h| h.count).sum();
            assert!(near as usize >= 2 * c.len());
            let by_cause: i32 = causes(&c).iter().map(|x| x.count).sum();
            assert_eq!(by_cause as usize, c.len());
        }
    }
}
