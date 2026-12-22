use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};

use crate::*;

static CLOCK: AtomicU64 = AtomicU64::new(0);

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn duration_since_start(&self) -> Duration {
        Duration::from_millis(CLOCK.load(Ordering::Relaxed))
    }
}

struct Stage {
    window: Rc<MinimalSoftwareWindow>,
    size: (u32, u32),
    mark: std::cell::Cell<u64>,
    out: std::path::PathBuf,
}

impl Stage {
    fn settle(&self) -> Vec<Rgb8Pixel> {
        let mut px = vec![Rgb8Pixel::default(); (self.size.0 * self.size.1) as usize];
        for _ in 0..32 {
            CLOCK.fetch_add(100, Ordering::Relaxed);
            slint::platform::update_timers_and_animations();
            self.window.request_redraw();
            self.window.draw_if_needed(|r| {
                r.render(&mut px, self.size.0 as usize);
            });
        }
        px
    }
    fn resize(&mut self, w: u32, h: u32) {
        self.size = (w, h);
        self.window.set_size(PhysicalSize::new(w, h));
    }
    fn step(&self, to: u64) {
        while CLOCK.load(Ordering::Relaxed) < self.mark.get() + to {
            CLOCK.fetch_add(10, Ordering::Relaxed);
            slint::platform::update_timers_and_animations();
            self.draw();
        }
    }
    fn redraws(&self, ms: u64) -> (u32, f64) {
        let mut px = vec![Rgb8Pixel::default(); (self.size.0 * self.size.1) as usize];
        let (mut drawn, mut spent) = (0, 0.);
        for _ in 0..ms / 10 {
            CLOCK.fetch_add(10, Ordering::Relaxed);
            slint::platform::update_timers_and_animations();
            let from = std::time::Instant::now();
            if self.window.draw_if_needed(|r| {
                r.render(&mut px, self.size.0 as usize);
            }) {
                drawn += 1;
                spent += from.elapsed().as_secs_f64() * 1000.;
            }
        }
        (drawn, spent / drawn.max(1) as f64)
    }
    fn draw(&self) -> Vec<Rgb8Pixel> {
        let mut px = vec![Rgb8Pixel::default(); (self.size.0 * self.size.1) as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|r| {
            r.render(&mut px, self.size.0 as usize);
        });
        px
    }
    fn shot(&self, name: &str) {
        self.save(name, &self.settle());
    }
    fn save(&self, name: &str, px: &[Rgb8Pixel]) {
        let file = std::fs::File::create(self.out.join(format!("{name}.png"))).unwrap();
        let mut e = png::Encoder::new(file, self.size.0, self.size.1);
        e.set_color(png::ColorType::Rgb);
        let bytes: Vec<u8> = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        e.write_header().unwrap().write_image_data(&bytes).unwrap();
    }
    fn at(&self, x: f32, y: f32) {
        self.window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
    }
    fn click(&self, x: f32, y: f32) {
        let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
        self.at(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.window
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        self.settle();
    }
    fn shortcut(&self, key: char) {
        let control = slint::platform::Key::Control;
        self.window.dispatch_event(WindowEvent::KeyPressed {
            text: control.into(),
        });
        self.window
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        self.window.dispatch_event(WindowEvent::KeyReleased {
            text: control.into(),
        });
        self.settle();
    }
    fn wheel(&self, delta_y: f32) {
        let position = LogicalPosition::new(300., 400.);
        self.at(300., 400.);
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.,
            delta_y,
        });
        self.settle();
    }
}

#[test]
#[ignore = "reads this PC's event log and writes pictures"]
fn draw_every_screen() {
    let out =
        std::path::PathBuf::from(std::env::var("POSTMORTEM_SHOTS").expect("POSTMORTEM_SHOTS"));
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let ui = App::new().unwrap();
    prepare(&ui);
    ui.show().unwrap();
    finish(&ui, engine::scan(None).map_err(|e| e.to_string()), false);
    let mut s = Stage {
        window,
        size: (1180, 800),
        mark: Default::default(),
        out,
    };

    for (w, h) in [(1180, 800), (920, 620)] {
        s.resize(w, h);
        for dark in [true, false] {
            ui.global::<Theme>().set_dark(dark);
            for screen in 0..5 {
                ui.set_screen(screen);
                s.settle();
                s.shot(&format!(
                    "{w}-{}-{screen}",
                    if dark { "dark" } else { "light" }
                ));
                if screen == 0 || screen == 2 {
                    s.wheel(-420.);
                    s.shot(&format!("{w}-{dark}-{screen}-mid"));
                    s.wheel(-5000.);
                    s.shot(&format!(
                        "{w}-{}-{screen}-end",
                        if dark { "dark" } else { "light" }
                    ));
                }
            }
        }
    }
    s.resize(1180, 800);
    ui.global::<Theme>().set_dark(true);
    ui.set_screen(0);
    s.at(30., 29.);
    s.shot("hover-lights");
    ui.set_scanning(true);
    s.shot("scanning");
    ui.set_scanning(false);
    s.at(1100., 29.);
    s.shot("hover-scan");
    s.click(490., 29.);
    s.shot("clicked-tab");

    // Clicks and typing reach the right things. Nothing here saves or copies.
    let data = ui.global::<Data>();
    assert_eq!(ui.get_screen(), 1);
    s.click(300., 300.);
    assert_eq!(data.get_crash_at(), 0);
    s.shortcut('4');
    assert_eq!(ui.get_screen(), 3);
    s.wheel(-9000.);
    s.shot("codes-scrolled");
    s.click(300., 266.);
    for c in "page_fault".chars() {
        s.window
            .dispatch_event(WindowEvent::KeyPressed { text: c.into() });
        s.window
            .dispatch_event(WindowEvent::KeyReleased { text: c.into() });
    }
    assert!((1..379).contains(&data.get_codes_found()));
    s.click(300., 330.);
    s.shot("codes-search");
    assert!(data.get_code().name.contains("PAGE_FAULT"));
    s.shortcut('3');
    assert_eq!(ui.get_screen(), 2);
    data.set_fix_open(1);
    s.at(60., 100.);
    s.shot("fix-guide");
    s.mark.set(CLOCK.load(Ordering::Relaxed));
    data.set_fix_open(2);
    for ms in [60, 140, 240] {
        s.step(ms);
        s.save(&format!("fold-{ms}"), &s.draw());
    }
    s.shot("fold-done");
    data.set_fix_open(0);
    s.at(140., 440.);
    s.shot("fix-hover");
    for dark in [true, false] {
        ui.global::<Theme>().set_dark(dark);
        let theme = if dark { "dark" } else { "light" };
        ui.set_screen(1);
        data.set_crash_at(3);
        s.at(300., 510.);
        s.shot(&format!("rows-{theme}"));
        ui.set_screen(0);
        s.at(200., 214.);
        s.shot(&format!("button-{theme}"));
    }
    ui.set_screen(0);
    s.at(560., 29.);
    s.shot("nav-hover");
    ui.set_screen(1);
    s.settle();
    ui.set_screen(0);
    s.mark.set(CLOCK.load(Ordering::Relaxed));
    for ms in [120, 350, 700] {
        s.step(ms);
        s.save(&format!("intro-{ms}"), &s.draw());
    }
    s.at(290., 460.);
    s.shot("line-hover");
    s.wheel(-420.);
    s.at(200., 355.);
    s.shot("graphs-causes");
    s.at(1070., 360.);
    s.shot("graphs-hours");
    s.wheel(5000.);
    s.at(1088., 510.);
    s.shot("ring-hover");
    ui.global::<Theme>().set_dark(true);
    s.at(910., 450.);
    s.shot("ring-miss");
    let (drawn, _) = s.redraws(3000);
    println!("top of the page: {drawn} redraws in 3s");
    assert_eq!(drawn, 0, "the page must rest when nothing moves");
    s.wheel(-5000.);
    s.shot("light-1");
    s.at(590., 742.);
    s.shot("credit-hover");
    s.wheel(330.);
    s.at(800., 400.);
    s.shot("finding-hover");
    s.wheel(-5000.);
    s.at(30., 760.);
    ui.set_screen(1);
    s.settle();
    s.at(300., 270.);
    s.settle();
    s.at(300., 510.);
    s.shot("icon-hover");
    ui.set_screen(0);
    s.settle();
    s.wheel(-5000.);
    let (drawn, each) = s.redraws(3000);
    println!("light on screen: {drawn} redraws in 3s, {each:.2} ms each");
    assert!((60..=100).contains(&drawn), "{drawn}");
    for _ in 0..4 {
        s.settle();
    }
    s.shot("light-2");
    ui.set_screen(2);
    ui.set_notice("Couldn't save that. This is what a problem looks like.".into());
    s.shot("notice");
    ui.set_notice("".into());
    data.set_auto_update(true);
    data.set_update_note(
        "Version 0.1.1 is ready. It opens the next time you start Postmortem.".into(),
    );
    data.set_update_ready(true);
    ui.set_screen(0);
    s.settle();
    s.wheel(-5000.);
    s.shot("update-ready");
}

#[test]
#[ignore = "writes pictures"]
fn draw_the_installer() {
    let out =
        std::path::PathBuf::from(std::env::var("POSTMORTEM_SHOTS").expect("POSTMORTEM_SHOTS"));
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let place = setup::Place::real().unwrap();
    for removing in [false, true] {
        let ui = Setup::new().unwrap();
        prepare_setup(&ui, &place, removing);
        ui.set_installed("".into());
        ui.show().unwrap();
        let mut s = Stage {
            window: window.clone(),
            size: (720, 480),
            mark: Default::default(),
            out: out.clone(),
        };
        s.resize(720, 480);
        let name = if removing { "remove" } else { "setup" };
        s.at(700., 470.);
        s.shot(&format!("{name}-ask"));
        s.at(100., 404.);
        s.shot(&format!("{name}-hover"));
        s.click(200., 306.);
        s.shot(&format!("{name}-choice"));
        if removing {
            assert!(ui.get_forget());
        } else {
            assert!(!ui.get_updates() && ui.get_desktop());
            s.click(550., 306.);
            assert!(!ui.get_desktop());
            for (installed, shot) in [("0.0.9", "setup-update"), (VERSION, "setup-again")] {
                ui.set_installed(installed.into());
                s.shot(shot);
            }
        }
        s.at(700., 470.);
        s.settle();
        s.mark.set(CLOCK.load(Ordering::Relaxed));
        ui.set_stage(1);
        for ms in [500, 750] {
            s.step(ms);
            s.save(&format!("{name}-work-{ms}"), &s.draw());
        }
        s.settle();
        ui.set_stage(2);
        s.shot(&format!("{name}-done"));
        let (drawn, _) = s.redraws(2000);
        assert_eq!(drawn, 0, "nothing should move once it's finished");
        ui.set_problem(r"Couldn't write to C:\Users\someone\AppData\Local\Programs\Postmortem\Postmortem.exe. Access is denied. (os error 5)".into());
        ui.set_stage(3);
        s.shot(&format!("{name}-failed"));
        ui.hide().unwrap();
    }
}
