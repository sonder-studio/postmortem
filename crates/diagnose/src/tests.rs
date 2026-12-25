use super::*;
use chrono::{DateTime, Utc};

fn at(minutes: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_790_000_000 + minutes * 60, 0).unwrap()
}
fn incident(day: i64, code: Option<u32>) -> Incident {
    Incident {
        kind: if code.is_some() {
            Kind::BlueScreen
        } else {
            Kind::SuddenStop
        },
        restarted_at: at(day * 1440),
        last_alive: Some(at(day * 1440 - 20)),
        stop_code: code,
        params: None,
        dump_path: None,
    }
}
fn blue(codes: &[u32]) -> Vec<Incident> {
    codes
        .iter()
        .enumerate()
        .map(|(i, c)| incident(i as i64, Some(*c)))
        .collect()
}
fn event(minutes: i64, detail: Detail) -> Event {
    Event {
        time: at(minutes),
        record: 0,
        detail,
    }
}
fn ctx() -> Context {
    Context {
        dumps_enabled: Some(false),
        system_disk: Some(0),
    }
}

#[test]
fn real_case_mixed_corruption() {
    let mut incidents = blue(&[0x139, 0xBE, 0x13A, 0x3B, 0x1A, 0x164]);
    incidents.extend((10..15).map(|d| incident(d, None)));
    let mut events: Vec<Event> = (0..193)
        .map(|m| event(30_000 + m, Detail::DiskError { disk: Some(2) }))
        .collect();
    events.extend((0..14).map(|m| event(7 * 1440 + 600 + m, Detail::GpuError)));

    let d = diagnose(&incidents, &events, &ctx());
    assert_eq!(
        (d.cause, d.confidence),
        (Some(Cause::Memory), Confidence::Medium)
    );
    assert_eq!(d.supports.len(), 2);
    assert_eq!(
        d.set_aside.len(),
        2,
        "drive and graphics errors are noise here"
    );
    assert_eq!(d.missing.len(), 2);
    assert_eq!(d.steps[0].action, Some(Action::EnableDumps));
    assert_eq!((d.matching, d.blue_screens), (4, 6));
}

#[test]
fn one_crash_is_never_enough() {
    for code in CORRUPTION.iter().chain(GRAPHICS).chain(STORAGE) {
        let d = diagnose(&blue(&[*code]), &[], &ctx());
        assert_eq!(
            (d.cause, d.confidence),
            (None, Confidence::NotSure),
            "{code:#x}"
        );
    }
}

#[test]
fn sudden_stops_alone_are_not_sure() {
    let all: Vec<_> = (0..6).map(|d| incident(d, None)).collect();
    let d = diagnose(&all, &[], &ctx());
    assert_eq!(d.confidence, Confidence::NotSure);
    assert_eq!(d.missing.len(), 1);
}

#[test]
fn no_incidents() {
    let d = diagnose(&[], &[event(0, Detail::GpuError)], &ctx());
    assert_eq!(d.confidence, Confidence::NoCrashes);
    assert!(d.steps.is_empty() && d.set_aside.is_empty() && d.missing.is_empty());
}

#[test]
fn same_code_every_time_is_not_blamed_on_ram() {
    let d = diagnose(&blue(&[0x139; 5]), &[], &ctx());
    assert_eq!(d.cause, None);
}

#[test]
fn graphics_needs_two_sources_for_high() {
    let incidents = blue(&[0x116, 0x116, 0x119]);
    assert_eq!(
        diagnose(&incidents, &[], &ctx()).confidence,
        Confidence::Medium
    );

    let events = [
        event(-25, Detail::GpuError),
        event(1440 - 21, Detail::GpuError),
    ];
    let d = diagnose(&incidents, &events, &ctx());
    assert_eq!(
        (d.cause, d.confidence),
        (Some(Cause::Graphics), Confidence::High)
    );
}

#[test]
fn system_drive_errors_count_but_other_drives_do_not() {
    let incidents = blue(&[0x7A, 0x7A]);
    let near = |disk| [event(-22, Detail::DiskError { disk: Some(disk) })];
    let d = diagnose(&incidents, &near(0), &ctx());
    assert_eq!(
        (d.cause, d.confidence),
        (Some(Cause::Storage), Confidence::High)
    );
    assert_eq!(d.steps[0].title, "Back up your files");

    let d = diagnose(&incidents, &near(2), &ctx());
    assert_eq!(d.confidence, Confidence::Medium);
    assert_eq!(d.set_aside.len(), 1);
}

#[test]
fn hardware_faults_and_matching_code_agree() {
    let d = diagnose(&blue(&[0x124]), &[event(0, fault(Part::Processor))], &ctx());
    assert_eq!(
        (d.cause, d.confidence),
        (Some(Cause::Processor), Confidence::High)
    );
}

#[test]
fn conflicting_leads_are_not_sure() {
    let d = diagnose(&blue(&[0x1A, 0x139, 0x50, 0x116, 0x119]), &[], &ctx());
    assert_eq!(d.confidence, Confidence::NotSure);
    assert_eq!(d.cause, None);
}

#[test]
fn every_step_has_a_guide_and_dumps_are_verified_when_on() {
    let cases: [&[u32]; 5] = [
        &[0x1A, 0x50, 0xBE],
        &[0x116, 0x116, 0x119],
        &[0x7A, 0x7A],
        &[0x124, 0x101],
        &[0x3B],
    ];
    for codes in cases {
        for on in [Some(true), Some(false), None] {
            let d = diagnose(
                &blue(codes),
                &[],
                &Context {
                    dumps_enabled: on,
                    system_disk: None,
                },
            );
            assert!(d.steps.len() >= 2 && d.steps.iter().all(|s| !s.guide.is_empty()));
            let dumps = d
                .steps
                .iter()
                .find(|s| s.title == "Turn on crash dumps")
                .unwrap();
            assert_eq!(dumps.verified, on == Some(true));
            assert_eq!(dumps.action.is_none(), on == Some(true));
        }
    }
}

fn fault(part: Part) -> Detail {
    Detail::HardwareError { part }
}
fn hardware(source: u64) -> Incident {
    Incident {
        params: Some([source, 1, 2, 3]),
        ..incident(0, Some(0x124))
    }
}

#[test]
fn a_few_crashes_never_explain_the_rest() {
    let mut codes = vec![0xD1; 20];
    codes.extend([0x116, 0x116]);
    assert_eq!(diagnose(&blue(&codes), &[], &ctx()).cause, None);
    codes = vec![0xD1; 47];
    codes.extend([0x1A, 0x50, 0xBE]);
    assert_eq!(diagnose(&blue(&codes), &[], &ctx()).cause, None);

    let stops: Vec<_> = (0..30).map(|d| incident(d, None)).collect();
    let gpu = [
        event(-21, Detail::GpuError),
        event(1440 - 21, Detail::GpuError),
    ];
    assert_eq!(diagnose(&stops, &gpu, &ctx()).cause, None);
    assert_eq!(
        diagnose(&stops[..2], &gpu, &ctx()).cause,
        Some(Cause::Graphics)
    );
}

#[test]
fn mixed_codes_still_point_to_memory() {
    let d = diagnose(&blue(&[0x1A, 0x50, 0x3B, 0xD1, 0x1E]), &[], &ctx());
    assert_eq!(d.cause, Some(Cause::Memory));
}

#[test]
fn only_processor_faults_blame_the_processor() {
    let d = diagnose(&[hardware(0)], &[], &ctx());
    assert_eq!((d.cause, d.matching), (Some(Cause::Processor), 1));
    for source in [2, 3, 4, 5] {
        let d = diagnose(&[hardware(source)], &[], &ctx());
        assert_eq!((d.cause, d.matching, d.missing.len()), (None, 0, 2));
    }
    for (part, aside) in [(Part::Device, 1), (Part::Unknown, 0)] {
        let d = diagnose(&blue(&[0x101]), &[event(-900_000, fault(part))], &ctx());
        assert_eq!(d.confidence, Confidence::Medium);
        assert_eq!((d.set_aside.len(), d.missing.len()), (aside, 2 - aside));
    }
    let d = diagnose(&[hardware(4)], &[event(0, fault(Part::Device))], &ctx());
    assert_eq!((d.set_aside.len(), d.missing.len()), (0, 3));
    let d = diagnose(
        &blue(&[0x1A, 0x50, 0xBE]),
        &[event(0, fault(Part::Memory))],
        &ctx(),
    );
    assert_eq!(
        (d.cause, d.confidence),
        (Some(Cause::Memory), Confidence::High)
    );
}

#[test]
fn drive_errors_ask_for_a_backup_even_when_unsure() {
    let one = [event(-22, Detail::DiskError { disk: Some(0) })];
    let d = diagnose(&[incident(0, None)], &one, &ctx());
    assert_eq!(d.cause, None, "one crash is never enough");
    assert_eq!(d.steps[0].title, "Back up your files");
    assert!(d
        .steps
        .iter()
        .any(|s| s.title == "Check the drive's health"));

    let lost = [event(-22, Detail::DiskError { disk: None })];
    let d = diagnose(&[incident(0, None)], &lost, &ctx());
    assert!(d.set_aside[0].ends_with("couldn't be identified."));
    assert_ne!(d.steps[0].title, "Back up your files");
}

#[test]
fn crashes_started_on_purpose_are_not_evidence() {
    let d = diagnose(&blue(&[0x1A, 0x139, 0xE2, 0x1C8]), &[], &ctx());
    assert_eq!((d.cause, d.blue_screens), (None, 4));
}

#[test]
fn bios_changes_mention_the_recovery_key() {
    let d = diagnose(&[hardware(0)], &[], &ctx());
    for title in ["Remove any overclock", "Update the BIOS"] {
        let s = d.steps.iter().find(|s| s.title == title).unwrap();
        assert!(s.guide.iter().any(|g| g.contains("BitLocker")), "{title}");
    }
}
