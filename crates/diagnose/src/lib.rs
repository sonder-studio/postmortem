use std::collections::BTreeSet;

use chrono::TimeDelta;
use collect::event::{Detail, Event};
use collect::incident::{Incident, Kind};
use serde::Serialize;

#[derive(Debug, Clone, Default)]
pub struct Context {
    pub dumps_enabled: Option<bool>,
    pub system_disk: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Memory,
    Graphics,
    Storage,
    Processor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    NotSure,
    NoCrashes,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub title: String,
    pub detail: String,
    pub guide: Vec<String>,
    pub action: Option<Action>,
    pub verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    EnableDumps,
    OpenMemoryTest,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Diagnosis {
    pub cause: Option<Cause>,
    pub confidence: Confidence,
    pub matching: usize,
    pub blue_screens: usize,
    pub headline: String,
    pub detail: String,
    pub supports: Vec<String>,
    pub against: Vec<String>,
    pub set_aside: Vec<String>,
    pub missing: Vec<String>,
    pub steps: Vec<Step>,
}

impl Diagnosis {
    pub fn fits(&self, code: u32) -> bool {
        family(self.cause).contains(&code)
    }
}

fn family(cause: Option<Cause>) -> &'static [u32] {
    match cause {
        Some(Cause::Memory) => CORRUPTION,
        Some(Cause::Graphics) => GRAPHICS,
        Some(Cause::Storage) => STORAGE,
        Some(Cause::Processor) => PROCESSOR,
        None => &[],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    StopCodes,
    HardwareLog,
    GraphicsLog,
    DiskLog,
}

struct Finding {
    cause: Cause,
    weight: i32,
    source: Source,
    text: String,
}

const CORRUPTION: &[u32] = &[
    0x19, 0x1A, 0x50, 0xBE, 0xC2, 0xC5, 0xFC, 0x109, 0x139, 0x13A,
];
const GRAPHICS: &[u32] = &[0x116, 0x117, 0x119, 0x141];
const STORAGE: &[u32] = &[0x24, 0x7A, 0x7B, 0x154];
const PROCESSOR: &[u32] = &[0x101, 0x124];

const JUST_BEFORE: TimeDelta = TimeDelta::minutes(10);

pub fn diagnose(incidents: &[Incident], events: &[Event], ctx: &Context) -> Diagnosis {
    let codes: Vec<u32> = incidents.iter().filter_map(|i| i.stop_code).collect();
    let mut findings = Vec::new();
    let mut set_aside = Vec::new();

    memory(&codes, &mut findings);
    graphics(&codes, incidents, events, &mut findings, &mut set_aside);
    storage(
        &codes,
        incidents,
        events,
        ctx,
        &mut findings,
        &mut set_aside,
    );
    processor(&codes, events, &mut findings);

    let score = |c: Cause| {
        findings
            .iter()
            .filter(|f| f.cause == c)
            .map(|f| f.weight)
            .sum::<i32>()
    };
    let mut ranked = [
        Cause::Memory,
        Cause::Graphics,
        Cause::Storage,
        Cause::Processor,
    ]
    .map(|c| (score(c), c));
    ranked.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let ((best, cause), (second, _)) = (ranked[0], ranked[1]);

    let sources: BTreeSet<Source> = findings
        .iter()
        .filter(|f| f.cause == cause && f.weight > 0)
        .map(|f| f.source)
        .collect();
    let clear = best - second >= 2;
    let confidence = if incidents.is_empty() {
        Confidence::NoCrashes
    } else if clear && best >= 5 && sources.len() >= 2 {
        Confidence::High
    } else if clear && best >= 3 {
        Confidence::Medium
    } else {
        Confidence::NotSure
    };
    let cause = matches!(confidence, Confidence::High | Confidence::Medium).then_some(cause);

    let texts = |keep: &dyn Fn(&Finding) -> bool| {
        findings
            .iter()
            .filter(|f| keep(f))
            .map(|f| f.text.clone())
            .collect::<Vec<_>>()
    };
    let (supports, against) = match cause {
        Some(c) => (
            texts(&|f| f.cause == c && f.weight > 0),
            texts(&|f| f.cause == c && f.weight < 0),
        ),
        None => (texts(&|f| f.weight > 0), Vec::new()),
    };

    let sudden = incidents
        .iter()
        .filter(|i| i.kind == Kind::SuddenStop)
        .count();
    let mut missing = Vec::new();
    if !incidents.is_empty() {
        if !codes.is_empty() {
            missing.push(match ctx.dumps_enabled {
                Some(false) => {
                    "Crash dumps are turned off, so the drivers involved can't be checked.".into()
                }
                _ => {
                    "Crash dumps haven't been read yet, so the drivers involved are unknown.".into()
                }
            });
        }
        if sudden > 0 {
            missing.push(format!(
                "{} left no error code. {} could share this cause, or be a power problem.",
                count(sudden, "sudden stop"),
                if sudden == 1 { "It" } else { "They" },
            ));
        }
    }

    let (headline, detail) = words(cause, confidence);
    let family = family(cause);
    Diagnosis {
        cause,
        confidence,
        matching: codes.iter().filter(|c| family.contains(c)).count(),
        blue_screens: codes.len(),
        headline: headline.into(),
        detail: detail.into(),
        supports,
        against,
        set_aside,
        missing,
        steps: if incidents.is_empty() {
            Vec::new()
        } else {
            steps(cause, ctx)
        },
    }
}

fn memory(codes: &[u32], out: &mut Vec<Finding>) {
    let mut add = |weight, text: String| {
        out.push(Finding {
            cause: Cause::Memory,
            weight,
            source: Source::StopCodes,
            text,
        })
    };
    let hits = codes.iter().filter(|c| CORRUPTION.contains(c)).count();
    if hits == 0 {
        return;
    }
    // One such crash is weak evidence. Several are a pattern.
    add(
        hits.min(3) as i32,
        format!(
            "{hits} of {} reported damaged memory.",
            count(codes.len(), "blue screen")
        ),
    );

    let distinct = codes.iter().collect::<BTreeSet<_>>().len();
    if codes.len() >= 4 && distinct * 3 >= codes.len() * 2 {
        add(
            1,
            format!(
                "{distinct} different error codes in {}. One broken part of Windows usually repeats the same code.",
                count(codes.len(), "crash")
            ),
        );
    } else if codes.len() >= 3 && distinct == 1 {
        add(
            -2,
            "Every crash has the same code, which fits a single driver better than bad memory."
                .into(),
        );
    }
}

fn graphics(
    codes: &[u32],
    incidents: &[Incident],
    events: &[Event],
    out: &mut Vec<Finding>,
    set_aside: &mut Vec<String>,
) {
    let mut add = |weight, source, text| {
        out.push(Finding {
            cause: Cause::Graphics,
            weight,
            source,
            text,
        })
    };
    let hits = codes.iter().filter(|c| GRAPHICS.contains(c)).count();
    if hits > 0 {
        add(
            (hits + 1).min(4) as i32,
            Source::StopCodes,
            format!(
                "{hits} of {} named the graphics system.",
                count(codes.len(), "blue screen")
            ),
        );
    }

    let errors: Vec<&Event> = events
        .iter()
        .filter(|e| e.detail == Detail::GpuError)
        .collect();
    let near = crashes_after(incidents, &errors);
    if near > 0 {
        add(
            (near + 1).min(4) as i32,
            Source::GraphicsLog,
            format!(
                "The graphics driver reported errors right before {}.",
                count(near, "crash")
            ),
        );
    } else if !errors.is_empty() && !incidents.is_empty() {
        set_aside.push(format!(
            "{} from the graphics driver. None came right before a crash.",
            count(errors.len(), "error")
        ));
    }
}

fn storage(
    codes: &[u32],
    incidents: &[Incident],
    events: &[Event],
    ctx: &Context,
    out: &mut Vec<Finding>,
    set_aside: &mut Vec<String>,
) {
    let mut add = |weight, source, text| {
        out.push(Finding {
            cause: Cause::Storage,
            weight,
            source,
            text,
        })
    };
    let hits = codes.iter().filter(|c| STORAGE.contains(c)).count();
    if hits > 0 {
        add(
            (hits + 1).min(4) as i32,
            Source::StopCodes,
            format!(
                "{hits} of {} came from reading a drive.",
                count(codes.len(), "blue screen")
            ),
        );
    }

    let on_system = |e: &&Event| matches!(e.detail, Detail::DiskError { disk: Some(d) } if Some(d) == ctx.system_disk);
    let all: Vec<&Event> = events
        .iter()
        .filter(|e| matches!(e.detail, Detail::DiskError { .. }))
        .collect();
    let system: Vec<&Event> = all.iter().copied().filter(on_system).collect();
    let other = all.len() - system.len();

    if !system.is_empty() {
        let near = crashes_after(incidents, &system);
        add(
            if near > 0 { 3 } else { 1 },
            Source::DiskLog,
            format!(
                "The drive Windows runs from logged {}.",
                count(system.len(), "error")
            ),
        );
    }
    if other > 0 && !incidents.is_empty() {
        set_aside.push(if ctx.system_disk.is_some() {
            format!(
                "{}, but not on the drive Windows runs from.",
                count(other, "drive error")
            )
        } else {
            format!(
                "{}, on a drive that couldn't be identified.",
                count(other, "drive error")
            )
        });
    }
}

fn processor(codes: &[u32], events: &[Event], out: &mut Vec<Finding>) {
    let mut add = |weight, source, text| {
        out.push(Finding {
            cause: Cause::Processor,
            weight,
            source,
            text,
        })
    };
    let hits = codes.iter().filter(|c| PROCESSOR.contains(c)).count();
    if hits > 0 {
        add(
            (hits + 2).min(4) as i32,
            Source::StopCodes,
            format!(
                "{hits} of {} came from the processor.",
                count(codes.len(), "blue screen")
            ),
        );
    }
    let faults = events
        .iter()
        .filter(|e| e.detail == Detail::HardwareError)
        .count();
    if faults > 0 {
        add(
            2,
            Source::HardwareLog,
            format!("Windows logged {}.", count(faults, "hardware fault")),
        );
    }
}

fn crashes_after(incidents: &[Incident], errors: &[&Event]) -> usize {
    incidents
        .iter()
        .filter(|i| {
            let from = i.last_alive.unwrap_or(i.restarted_at) - JUST_BEFORE;
            errors
                .iter()
                .any(|e| e.time >= from && e.time <= i.restarted_at)
        })
        .count()
}

fn count(n: usize, noun: &str) -> String {
    let plural = match noun {
        "crash" => "crashes".to_string(),
        _ => format!("{noun}s"),
    };
    format!("{n} {}", if n == 1 { noun } else { &plural })
}

fn words(cause: Option<Cause>, confidence: Confidence) -> (&'static str, &'static str) {
    match cause {
        Some(Cause::Memory) => (
            "Something is corrupting your memory,",
            "most likely unstable RAM or a faulty driver.",
        ),
        Some(Cause::Graphics) => (
            "Your graphics card or its driver",
            "is the most likely cause.",
        ),
        Some(Cause::Storage) => (
            "Windows is having trouble reading its drive,",
            "so back up your files first.",
        ),
        Some(Cause::Processor) => (
            "Your processor is reporting faults,",
            "often from an overclock, heat or unstable power.",
        ),
        None if confidence == Confidence::NoCrashes => (
            "No crashes found.",
            "Windows hasn't logged any unexpected restarts.",
        ),
        None => (
            "Not sure yet.",
            "There isn't enough evidence to blame one thing.",
        ),
    }
}

fn steps(cause: Option<Cause>, ctx: &Context) -> Vec<Step> {
    let step = |title: &str, detail: &str, guide: &[&str]| Step {
        title: title.into(),
        detail: detail.into(),
        guide: guide.iter().map(|g| g.to_string()).collect(),
        action: None,
        verified: false,
    };
    let bios = "Restart the PC and keep tapping Delete or F2 until the BIOS opens.";
    let mut out = Vec::new();

    if cause == Some(Cause::Storage) {
        out.push(step(
            "Back up your files",
            "Do this before anything else.",
            &[
                "Plug in a USB drive or sign in to a cloud service.",
                "Copy your Documents, Pictures, Desktop and anything else you can't replace.",
                "Open a few of the copied files to make sure they work.",
            ],
        ));
    }
    if ctx.dumps_enabled != Some(true) {
        out.push(Step {
            action: Some(Action::EnableDumps),
            ..step(
                "Turn on crash dumps",
                if ctx.dumps_enabled == Some(false) {
                    "Yours are off, so Windows throws away the details of every crash. This keeps them."
                } else {
                    "Windows will then keep the details of every blue screen."
                },
                &[
                    "Press Turn on. Windows asks for permission, because this is a system setting.",
                    "Restart the PC when it suits you. The change starts working after that.",
                    "Each file is only a few MB. It stays on this PC.",
                ],
            )
        });
    } else {
        out.push(Step {
            verified: true,
            ..step(
                "Turn on crash dumps",
                "Windows will save details of the next blue screen.",
                &["This is already on. If you only just changed it, restart the PC once."],
            )
        });
    }

    match cause {
        Some(Cause::Memory) => out.extend([
            step("Run RAM at its default speed", "Faster memory profiles are a common cause of random crashes.", &[
                bios,
                "Find the memory profile setting. It's called EXPO, XMP or DOCP.",
                "Write down what it's set to now, so you can put it back later.",
                "Set it to Disabled or Auto, then save and exit. That's often F10.",
                "Use the PC as normal for as long as it usually takes to crash.",
            ]),
            Step {
                action: Some(Action::OpenMemoryTest),
                ..step("Test your RAM", "Any error at all means there's a problem.", &[
                    "Save your work, then press Open test and choose to restart. It takes a while.",
                    "Sign back in afterwards. Windows shows the result in a notification.",
                    "If it finds nothing, that isn't proof. Run MemTest86 from a USB stick overnight, which is stricter.",
                ])
            },
            step("Try one stick at a time", "This finds out which stick or slot is bad.", &[
                "Shut down, switch off the power supply and unplug the PC.",
                "Touch bare metal on the case, then take out all sticks but one.",
                "Check the motherboard manual for which slot to use with one stick.",
                "Use the PC for a while, then swap to the other stick.",
                "If it only crashes with one of them, that stick is the likely fault.",
            ]),
        ]),
        Some(Cause::Graphics) => out.extend([
            step("Remove any GPU overclock", "This includes undervolts.", &[
                "Open your tuning tool, such as MSI Afterburner.",
                "Press its reset button, and turn off applying settings at startup.",
                "Restart, then play or work as normal.",
            ]),
            step("Reinstall the graphics driver", "A clean install clears out damaged settings.", &[
                "Download the driver from NVIDIA, AMD or Intel's own site.",
                "Run it and choose the custom or clean install option.",
                "If crashes began with a new driver, install the version before it instead.",
            ]),
        ]),
        Some(Cause::Storage) => out.extend([
            step("Check the drive's health", "Drives often give a warning before they fail.", &[
                "Find your drive's brand in Device Manager, under Disk drives.",
                "Download the health tool from that brand's own site.",
                "If it shows warnings or errors, replace the drive soon.",
            ]),
            step("Reseat the drive", "A loose connection looks just like a bad drive.", &[
                "Shut down, switch off the power supply and unplug the PC.",
                "Take the drive out and push it back in firmly.",
                "If it uses a SATA cable, try a different one.",
            ]),
        ]),
        Some(Cause::Processor) => out.extend([
            step("Remove any overclock", "Default settings rule out the most common cause.", &[
                bios,
                "Take a photo of any settings you've changed.",
                "Choose Load Optimized Defaults, then save and exit.",
            ]),
            step("Check temperatures under load", "Overheating makes a processor fail or shut down.", &[
                "Open a temperature tool, such as HWiNFO.",
                "Play a game or render something for 15 minutes and watch the CPU temperature.",
                "If it stays near its limit, clean out dust and check the cooler is seated.",
            ]),
            step("Update the BIOS", "Updates often fix processor and memory stability.", &[
                "Find your exact motherboard model on its maker's support page.",
                "Follow their own steps for updating.",
                "Don't turn the PC off while it updates.",
            ]),
        ]),
        None => out.push(step("Keep using the PC", "More history makes a clearer answer.", &[
            "Carry on as normal.",
            "After the next crash, open this app and scan again.",
        ])),
    }
    out
}

#[cfg(test)]
mod tests;
