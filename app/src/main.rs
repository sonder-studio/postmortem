#![cfg_attr(not(test), windows_subsystem = "windows")]

mod setup;
mod view;
mod win;

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use collect::store::Store;
use diagnose::Action;
use engine::Report;
use knowledge::Explanation;
use slint::{ComponentHandle, Timer};

slint::include_modules!();

const VERSION: &str = env!("CARGO_PKG_VERSION");
const AFTER: &str = "--after";
const A_DAY: u64 = 20 * 60 * 60;

#[derive(Default)]
struct State {
    report: Option<Report>,
    done: Vec<String>,
    codes: Vec<Explanation>,
    reset: Timer,
    found: Option<update::Release>,
}

thread_local!(static STATE: RefCell<State> = RefCell::default());

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

fn store() -> collect::Result<Store> {
    Store::open(&engine::default_db()?)
}

fn save(ui: &App, key: &str, value: &str) {
    if let Err(e) = store().and_then(|s| s.set_setting(key, value)) {
        ui.set_notice(format!("Couldn't save that. {e}").into());
    }
}

// Off the main thread, so a broken event log cannot freeze the window.
fn scan(ui: &App, asked: bool) {
    if ui.get_scanning() {
        return;
    }
    ui.set_scanning(true);
    ui.set_fresh(false);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let started = Instant::now();
        let result = catch_unwind(|| {
            let db = engine::default_db().map_err(|e| e.to_string())?;
            engine::scan(Some(&db)).map_err(|e| e.to_string())
        })
        .unwrap_or_else(|_| Err("Something unexpected went wrong while scanning.".into()));
        if asked {
            // Long enough to see that something happened.
            std::thread::sleep(Duration::from_millis(900).saturating_sub(started.elapsed()));
        }
        let _ = weak.upgrade_in_event_loop(move |ui| finish(&ui, result, asked));
    });
}

fn finish(ui: &App, result: Result<Report, String>, asked: bool) {
    ui.set_scanning(false);
    match result {
        Ok(report) => {
            ui.set_failure("".into());
            ui.set_notice(match &report.history_problem {
                Some(p) => format!("This scan worked, but it couldn't be saved. {p}").into(),
                None if report.unreadable > 0 => {
                    "Part of the Windows event log couldn't be read, so a crash may be missing."
                        .into()
                }
                None => "".into(),
            });
            with(|s| {
                if !ui.get_ready() {
                    let data = ui.global::<Data>();
                    data.set_fix_open(view::next_fix(&report.diagnosis.steps, &s.done));
                    // Start on a crash that has something to say.
                    let newest = report.incidents.iter().position(|i| i.stop_code.is_some());
                    data.set_crash_at(newest.unwrap_or(0) as i32);
                    let code = newest
                        .and_then(|n| report.incidents[n].stop_code)
                        .unwrap_or(0x139);
                    let at = s.codes.iter().position(|c| c.code == code).unwrap_or(0);
                    view::show_code(ui, &s.codes, at);
                }
                view::show(ui, &report, &s.done);
                s.report = Some(report);
            });
            ui.set_ready(true);
            if asked {
                ui.set_fresh(true);
                reset_later(ui, |ui| ui.set_fresh(false));
            }
        }
        Err(e) if ui.get_ready() => {
            ui.set_notice(format!("Couldn't read the Windows event log. {e}").into());
        }
        Err(e) => ui.set_failure(e.into()),
    }
}

fn reset_later(ui: &App, f: impl Fn(&App) + 'static) {
    let weak = ui.as_weak();
    with(|s| {
        s.reset.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(2200),
            move || {
                if let Some(ui) = weak.upgrade() {
                    f(&ui);
                }
            },
        );
    });
}

fn toggle_fix(ui: &App, n: usize) {
    let saved = with(|s| {
        let steps = &s.report.as_ref()?.diagnosis.steps;
        let title = &steps.get(n)?.title;
        match s.done.iter().position(|d| d == title) {
            Some(at) => drop(s.done.remove(at)),
            None => s.done.push(title.clone()),
        }
        if s.done.contains(title) {
            ui.global::<Data>()
                .set_fix_open(view::next_fix(steps, &s.done));
        }
        view::show_fixes(ui, steps, &s.done, "");
        serde_json::to_string(&s.done).ok()
    });
    if let Some(json) = saved {
        save(ui, "fixes-done", &json);
    }
}

fn run_fix(ui: &App, n: usize) {
    let action = with(|s| s.report.as_ref()?.diagnosis.steps.get(n)?.action);
    match action {
        Some(Action::OpenMemoryTest) => {
            if let Err(e) = win::open_memory_test() {
                note(ui, &e);
            }
        }
        Some(Action::EnableDumps) => {
            ui.global::<Data>().set_fix_busy(n as i32);
            let owner = handle(ui.window()).unwrap_or(0);
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| win::ask_to_turn_on_dumps(owner)))
                    .unwrap_or_else(|_| Err("Something unexpected went wrong.".into()));
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.global::<Data>().set_fix_busy(-1);
                    match result {
                        // Only ticked if Windows now reports it as on.
                        Ok(()) => scan(&ui, true),
                        Err(e) => note(&ui, &e),
                    }
                });
            });
        }
        None => {}
    }
}

fn note(ui: &App, text: &str) {
    with(|s| {
        if let Some(r) = &s.report {
            view::show_fixes(ui, &r.diagnosis.steps, &s.done, text);
        }
    });
}

fn handle(window: &slint::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

enum Update {
    Current,
    Found(update::Release),
    Ready(update::Release),
}

fn fetch_update(found: Option<update::Release>, install: bool) -> update::Result<Update> {
    let release = match found {
        Some(release) => release,
        None => match update::newer(update::fetch, update::KEY)? {
            Some(release) => release,
            None => return Ok(Update::Current),
        },
    };
    if !install {
        return Ok(Update::Found(release));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    update::replace(&exe, &update::download(update::fetch, &release)?)?;
    Ok(Update::Ready(release))
}

fn check(ui: &App, asked: bool) {
    let data = ui.global::<Data>();
    if data.get_update_busy() || data.get_update_ready() {
        return;
    }
    let found = with(|s| s.found.clone());
    let install = data.get_auto_update() || found.is_some();
    data.set_update_busy(true);
    if asked {
        let text = if install && found.is_some() {
            "Updating"
        } else {
            "Checking"
        };
        data.set_update_note(text.into());
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| fetch_update(found, install)))
            .unwrap_or_else(|_| Err("Something unexpected went wrong.".into()));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let data = ui.global::<Data>();
            data.set_update_busy(false);
            let note = match result {
                Ok(Update::Current) if asked => "You have the latest version".into(),
                Ok(Update::Current) => String::new(),
                Ok(Update::Found(release)) => {
                    let text = format!("Version {} is available", update::name(release.version));
                    with(|s| s.found = Some(release));
                    data.set_update_found(true);
                    text
                }
                Ok(Update::Ready(release)) => {
                    data.set_update_ready(true);
                    format!(
                        "Version {} is ready. It opens the next time you start Postmortem.",
                        update::name(release.version)
                    )
                }
                Err(e) if asked => e,
                Err(_) => String::new(),
            };
            data.set_update_note(note.into());
        });
    });
}

fn restart(ui: &App) {
    let started = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args([AFTER, &std::process::id().to_string()])
            .spawn()
    });
    match started {
        Ok(_) => {
            let _ = slint::quit_event_loop();
        }
        Err(e) => ui.set_notice(format!("Couldn't restart. {e}").into()),
    }
}

fn connect(ui: &App) {
    fn on<A>(ui: &App, f: impl Fn(&App, A) + 'static) -> impl Fn(A) + 'static {
        let weak = ui.as_weak();
        move |a| {
            if let Some(ui) = weak.upgrade() {
                f(&ui, a);
            }
        }
    }
    let on0 = |f: fn(&App)| {
        let f = on(ui, move |ui, ()| f(ui));
        move || f(())
    };
    ui.on_scan(on0(|ui| scan(ui, true)));
    ui.on_dismiss(on0(|ui| ui.set_notice("".into())));
    ui.on_minimize(on0(|ui| ui.window().set_minimized(true)));
    ui.on_zoom(on0(|ui| {
        ui.window().set_maximized(!ui.window().is_maximized())
    }));
    ui.on_quit(on0(|_| {
        let _ = slint::quit_event_loop();
    }));
    ui.on_theme(on(ui, |ui, dark: bool| {
        ui.global::<Theme>().set_dark(dark);
        save(ui, "theme", if dark { "dark" } else { "light" });
    }));

    let weak = ui.as_weak();
    ui.global::<Theme>()
        .on_away(move || weak.upgrade().is_none_or(|ui| ui.window().is_minimized()));
    ui.global::<Theme>().on_words(|text| view::words(&text));
    let data = ui.global::<Data>();
    data.on_trace(view::trace);
    data.on_go(on(ui, |ui, n| ui.set_screen(n)));
    data.on_toggle_fix(on(ui, |ui, n: i32| toggle_fix(ui, n as usize)));
    data.on_run_fix(on(ui, |ui, n: i32| run_fix(ui, n as usize)));
    data.on_search(on(ui, |ui, q: slint::SharedString| {
        with(|s| view::show_codes(ui, &s.codes, &q))
    }));
    data.on_pick_code(on(ui, |ui, n: i32| {
        with(|s| view::show_code(ui, &s.codes, n as usize))
    }));
    data.on_open_docs(on(ui, |ui, url: slint::SharedString| {
        if let Err(e) = win::open_docs(&url) {
            ui.set_notice(e.into());
        }
    }));
    data.on_open_author(on0(|ui| {
        if let Err(e) = win::open_author() {
            ui.set_notice(e.into());
        }
    }));
    data.on_update(on0(|ui| check(ui, true)));
    data.on_restart(on0(restart));
    data.on_set_auto_update(on(ui, |ui, on: bool| {
        ui.global::<Data>().set_auto_update(on);
        save(ui, "updates", if on { "on" } else { "off" });
        if on {
            check(ui, true);
        }
    }));
    data.on_copy(on0(|ui| {
        match win::copy(&ui.global::<Data>().get_handoff()) {
            Ok(()) => {
                ui.global::<Data>().set_copied(true);
                reset_later(ui, |ui| ui.global::<Data>().set_copied(false));
            }
            Err(e) => ui.set_notice(format!("Couldn't copy. {e}").into()),
        }
    }));
}

// The window only exists once the event loop is running.
fn round_when_open<T: ComponentHandle + 'static>(ui: &T) {
    let weak = ui.as_weak();
    Timer::single_shot(Duration::from_millis(5), move || {
        let Some(ui) = weak.upgrade() else { return };
        match handle(ui.window()) {
            Some(hwnd) => win::round_corners(hwnd),
            None => round_when_open(&ui),
        }
    });
}

fn prepare(ui: &App) {
    connect(ui);
    ui.global::<Data>().set_version(VERSION.into());
    with(|s| {
        s.codes = knowledge::all();
        ui.global::<Data>().set_known_codes(s.codes.len() as i32);
        view::show_codes(ui, &s.codes, "");
    });
}

fn select_backend() -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()
}

fn run() -> Result<(), slint::PlatformError> {
    select_backend()?;
    let ui = App::new()?;
    prepare(&ui);

    let saved = store().ok();
    let get = |key| saved.as_ref().and_then(|s| s.setting(key));
    let dark = get("theme").map_or_else(win::prefers_dark, |t| t == "dark");
    ui.global::<Theme>().set_dark(dark);
    ui.global::<Theme>().set_motion(win::animations_on());
    with(|s| {
        s.done = get("fixes-done")
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default()
    });
    let automatic = get("updates").is_some_and(|v| v == "on");
    ui.global::<Data>().set_auto_update(automatic);
    let checked = get("updates-checked").and_then(|t| t.parse().ok());
    let due = automatic && checked.is_none_or(|t: u64| now().abs_diff(t) > A_DAY);
    if due {
        save(&ui, "updates-checked", &now().to_string());
    }
    drop(saved);
    if let Ok(exe) = std::env::current_exe() {
        update::tidy(&exe);
    }
    if let Ok(place) = setup::Place::real() {
        place.refresh(VERSION);
    }

    ui.show()?;
    round_when_open(&ui);
    scan(&ui, false);
    if due {
        check(&ui, false);
    }
    slint::run_event_loop()?;
    ui.hide()
}

fn run_setup(removing: bool) -> Result<(), String> {
    select_backend().map_err(|e| e.to_string())?;
    let place = std::sync::Arc::new(setup::Place::real()?);
    let ui = Setup::new().map_err(|e| e.to_string())?;
    prepare_setup(&ui, &place, removing);
    let leftover = std::sync::Arc::new(std::sync::Mutex::new(None));

    let (weak, to, left) = (ui.as_weak(), place.clone(), leftover.clone());
    ui.on_go(move || {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_stage(1);
        let (weak, place, left) = (ui.as_weak(), to.clone(), left.clone());
        let (updates, desktop, forget) = (ui.get_updates(), ui.get_desktop(), ui.get_forget());
        std::thread::spawn(move || {
            let started = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| {
                place.close_running();
                if removing {
                    *left.lock().map_err(|e| e.to_string())? = place.uninstall(forget)?;
                    return Ok(());
                }
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let bytes = std::fs::read(exe).map_err(|e| e.to_string())?;
                place.install(&bytes, VERSION, desktop)?;
                let choice = if updates { "on" } else { "off" };
                store()
                    .and_then(|s| s.set_setting("updates", choice))
                    .map_err(|e| format!("Installed, but your choices weren't saved. {e}"))
            }))
            .unwrap_or_else(|_| Err("Something unexpected went wrong.".into()));
            // Long enough for the ticks to finish filling.
            std::thread::sleep(Duration::from_millis(1500).saturating_sub(started.elapsed()));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if let Err(e) = &result {
                    ui.set_problem(e.into());
                }
                ui.set_stage(if result.is_ok() { 2 } else { 3 });
            });
        });
    });
    let weak = ui.as_weak();
    ui.on_launch(
        move || match std::process::Command::new(place.exe()).spawn() {
            Ok(_) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                if let Some(ui) = weak.upgrade() {
                    ui.set_problem(format!("Couldn't open it. {e}").into());
                    ui.set_stage(3);
                }
            }
        },
    );
    ui.show().map_err(|e| e.to_string())?;
    round_when_open(&ui);
    slint::run_event_loop().map_err(|e| e.to_string())?;
    let left = leftover.lock().ok().and_then(|mut l| l.take());
    if let Some(left) = left {
        setup::sweep(&left);
    }
    Ok(())
}

fn prepare_setup(ui: &Setup, place: &setup::Place, removing: bool) {
    ui.global::<Theme>().set_dark(true);
    ui.global::<Theme>().set_motion(win::animations_on());
    ui.global::<Theme>().on_words(|text| view::words(&text));
    let weak = ui.as_weak();
    ui.global::<Theme>()
        .on_away(move || weak.upgrade().is_none_or(|ui| ui.window().is_minimized()));
    ui.set_removing(removing);
    ui.set_version(VERSION.into());
    if let Some(version) = place.installed() {
        ui.set_installed(version.into());
        ui.set_desktop(place.on_desktop());
        let choice = store().ok().and_then(|s| s.setting("updates"));
        ui.set_updates(choice.is_none_or(|c| c == "on"));
    }
    let weak = ui.as_weak();
    ui.on_minimize(move || {
        if let Some(ui) = weak.upgrade() {
            ui.window().set_minimized(true);
        }
    });
    let weak = ui.as_weak();
    ui.on_quit(move || {
        // Closing halfway through would leave half an app behind.
        if weak.upgrade().is_none_or(|ui| ui.get_stage() != 1) {
            let _ = slint::quit_event_loop();
        }
    });
}

fn main() {
    win::lock_down_libraries();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == win::TURN_ON_DUMPS) {
        std::process::exit(i32::from(!win::turn_on_dumps()));
    }
    let removing = args.first().is_some_and(|a| a == setup::UNINSTALL);
    if removing || std::env::current_exe().is_ok_and(|e| setup::wanted(&e)) {
        match catch_unwind(|| run_setup(removing)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => win::fatal(&e),
            Err(_) => win::fatal("Something unexpected went wrong."),
        }
        return;
    }
    if let [flag, id] = &args[..] {
        if let (true, Ok(id)) = (flag == AFTER, id.parse()) {
            win::wait_for(id);
        }
    }
    if !win::first_copy() {
        return;
    }
    let problem = match catch_unwind(run) {
        Ok(Ok(())) => return,
        Ok(Err(e)) => e.to_string(),
        Err(_) => "Something unexpected went wrong.".into(),
    };
    win::fatal(&format!("Postmortem had to close. {problem}"));
}

#[cfg(test)]
mod shots;
