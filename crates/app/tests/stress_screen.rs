//! Clicks through a stress test in the real window. The load is a dummy that
//! only sleeps.

#![cfg(all(target_os = "linux", debug_assertions))]

use debloatedstats::drill::{Behaviour, FakeCpu};
use debloatedstats::paths::Paths;
use debloatedstats::ui::{TestBench, Window};
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use ds_core::settings::Settings;
use ds_core::theme::Theme;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn dummy_worker(_: &str, _: &str, _: Duration) -> std::io::Result<Command> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_debloatedstats"));
    command.args(["--worker", "dummy", "--seconds", "60"]);
    Ok(command)
}

fn bench() -> TestBench {
    TestBench {
        provider: || Box::new(FakeCpu::new(Behaviour::Safe)),
        worker: dummy_worker,
        on_battery: || false,
        minute: Duration::from_secs(60),
    }
}

struct App {
    window: Harness<'static, Window>,
    paths: Paths,
    _home: TempDir,
}

impl App {
    fn open(bench: TestBench) -> App {
        App::open_with(bench, |_| {}, [960.0, 640.0])
    }

    fn open_with(bench: TestBench, prepare: impl FnOnce(&Paths), size: [f32; 2]) -> App {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: home.path().join("config"),
            data: home.path().join("data"),
        };
        prepare(&paths);
        let window = Window::new((bench.provider)(), bench, paths.clone(), || {});
        let mut app = App {
            window: Harness::builder()
                .with_size(size)
                .build_ui_state(|ui, window: &mut Window| window.show(ui), window),
            paths,
            _home: home,
        };
        app.wait_for("the sensors", |app| app.window.state().ready());
        app
    }

    fn wait_for(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "waited too long for {what}"
            );
            std::thread::sleep(Duration::from_millis(10));
            self.window.run_steps(1);
        }
        self.window.run_steps(2);
    }

    fn click(&mut self, label: &str) {
        self.window.get_by_label(label).click();
        self.window.run_steps(3);
    }

    fn sees(&self, part: &str) -> bool {
        self.window
            .query_all_by_label_contains(part)
            .next()
            .is_some()
    }

    fn start(&mut self) {
        self.click("Stress test");
        self.click("Continue");
        self.click("Start test");
    }
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        !stat
            .rsplit(')')
            .next()
            .unwrap()
            .trim_start()
            .starts_with('Z')
    })
}

#[test]
fn nothing_runs_before_the_user_confirms() {
    let mut app = App::open(bench());
    app.click("Stress test");
    assert!(app.sees("Made-up CPU"));
    app.click("Continue");
    for part in ["10 min", "95 °C", "Save your work"] {
        assert!(app.sees(part), "the confirmation mentions {part}");
    }
    assert_eq!(app.window.state().worker_pid(), None);
    app.click("Back");
    assert!(app.sees("Continue"));
}

#[test]
fn a_test_runs_and_stops_from_any_tab() {
    let mut app = App::open(bench());
    app.start();
    let pid = app.window.state().worker_pid().unwrap();
    assert!(alive(pid));
    assert!(app.sees("Testing"));
    for tab in ["Readings", "Settings", "Stress test"] {
        app.click(tab);
        assert!(app.sees("Stop now"), "{tab}");
    }
    app.click("Readings");
    app.click("Stop now");
    app.wait_for("the end", |app| !app.sees("Stop now"));
    assert!(!alive(pid));
    app.click("Stress test");
    assert!(app.sees("Inconclusive") && app.sees("You stopped the test early"));
    assert!(app.sees("Open report"));
    app.click("New test");
    assert!(app.sees("Continue"));
}

#[test]
fn a_refusal_says_why_and_starts_nothing() {
    let mut app = App::open(TestBench {
        on_battery: || true,
        ..bench()
    });
    app.start();
    assert!(app.sees("running on battery"));
    assert_eq!(app.window.state().worker_pid(), None);
    assert!(!app.sees("Stop now"));
}

#[test]
fn closing_the_window_ends_the_test() {
    let mut app = App::open(bench());
    app.start();
    let pid = app.window.state().worker_pid().unwrap();
    assert!(alive(pid));
    drop(app);
    assert!(!alive(pid));
}

#[test]
fn stop_stays_reachable_in_a_tiny_window_with_huge_text() {
    for compact in [false, true] {
        let mut app = App::open_with(
            bench(),
            |paths| {
                let theme = Theme {
                    text_size: 40.0,
                    ..Theme::dark()
                };
                theme.save(&paths.themes(), "huge").unwrap();
                let settings = Settings {
                    compact,
                    theme: "huge".into(),
                    ..Settings::default()
                };
                settings.save(&paths.settings()).unwrap();
            },
            [960.0, 1400.0],
        );
        app.start();
        for tab in ["Stress test", "Settings", "Readings"] {
            app.window.set_size([960.0, 1400.0].into());
            app.window.run_steps(3);
            app.click(tab);
            app.window.set_size([320.0, 240.0].into());
            app.window.run_steps(3);
            let stop = app.window.get_by_label("Stop now").rect();
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, [320.0, 240.0].into());
            assert!(window.contains_rect(stop), "{tab} {compact}: {stop:?}");
        }
        app.click("Stop now");
        app.wait_for("the end", |app| !app.sees("Stop now"));
    }
}

#[test]
fn a_test_cut_off_last_time_is_explained_at_the_start() {
    let mut first = App::open(bench());
    first.start();
    // Copy the files of the running test, as if the PC had gone down right now.
    let reports = first.paths.data.join("reports");
    let copy = |paths: &Paths| {
        std::fs::create_dir_all(&paths.data).unwrap();
        let copied = Command::new("cp")
            .arg("-r")
            .args([&reports, &paths.data])
            .status();
        assert!(copied.unwrap().success());
    };
    let second = App::open_with(bench(), copy, [960.0, 640.0]);
    assert!(second.sees("was cut off"));
}

/// Two graphics cards. The second is warmer.
struct TwoCards(FakeCpu);

impl Provider for TwoCards {
    fn discover(&mut self) -> Vec<SensorInfo> {
        ["cool", "warm"]
            .map(|card| {
                SensorInfo::new(Component::Gpu, card, card, format!("{card}/temp"))
                    .measures(Kind::Temperature, "Junction temperature")
                    .primary(true)
                    .critical(Some(110.0))
            })
            .into()
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        // Keeps moving, as a real temperature does.
        let moving = self.0.sample()[0].1.value().unwrap() % 1.0 * 0.4;
        vec![
            (SensorId("cool/temp".into()), Reading::Value(41.0 + moving)),
            (SensorId("warm/temp".into()), Reading::Value(77.0 + moving)),
        ]
    }
}

#[test]
fn the_screen_shows_the_card_being_tested() {
    let provider = || Box::new(TwoCards(FakeCpu::new(Behaviour::Safe))) as Box<dyn Provider>;
    let mut app = App::open(TestBench {
        provider,
        ..bench()
    });
    app.click("Stress test");
    app.click("Graphics: warm");
    app.click("Continue");
    app.click("Start test");
    app.wait_for("a temperature", |app| app.sees("77."));
    assert!(!app.sees("41."));
}

/// A worker for tests whose minutes last a second.
fn quick_worker(_: &str, _: &str, duration: Duration) -> std::io::Result<Command> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_debloatedstats"));
    let seconds = duration.as_secs().to_string();
    command.args(["--worker", "dummy", "--seconds", &seconds]);
    Ok(command)
}

#[test]
fn a_pass_can_be_saved_and_later_runs_are_compared_with_it() {
    let bench = TestBench {
        worker: quick_worker,
        minute: Duration::from_secs(1),
        ..bench()
    };
    let mut app = App::open(bench);
    let run = |app: &mut App| {
        app.click("Stress test");
        app.click("2 minutes");
        app.click("Continue");
        app.click("Start test");
        app.wait_for("the verdict", |app| app.sees("Open report"));
        assert!(app.sees("Pass"));
    };
    run(&mut app);
    assert!(!app.sees("your baseline from"));
    app.click("Save as baseline");
    assert!(app.sees("Saved as your baseline"));
    app.click("New test");
    run(&mut app);
    assert!(app.sees("your baseline from"));
}

#[test]
fn a_stopped_test_cannot_become_a_baseline() {
    let mut app = App::open(bench());
    app.start();
    app.click("Stop now");
    app.wait_for("the verdict", |app| {
        app.sees("Open report") || !app.sees("Stop now")
    });
    app.click("Stress test");
    assert!(app.sees("Inconclusive"));
    assert!(!app.sees("Save as baseline"));
}

/// Draws each step with this PC's sensors and a load that only sleeps. Run it
/// with `DS_SHOTS=<folder> cargo test --test stress_screen -- --ignored`.
#[test]
#[ignore = "only for looking at the result"]
fn screenshots() {
    let folder = std::path::PathBuf::from(std::env::var("DS_SHOTS").unwrap());
    for (name, theme, size) in [
        ("dark", "dark", [960.0, 640.0]),
        ("narrow-light", "light", [380.0, 640.0]),
    ] {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: home.path().join("config"),
            data: home.path().join("data"),
        };
        let compact = size[0] < 500.0;
        Settings {
            compact,
            theme: theme.into(),
            ..Settings::default()
        }
        .save(&paths.settings())
        .unwrap();
        let bench = TestBench {
            provider: ds_platform::provider,
            ..bench()
        };
        let window = Window::new(ds_platform::provider(), bench, paths.clone(), || {});
        std::thread::sleep(Duration::from_secs(1));
        let window = Harness::builder()
            .with_size(size)
            .wgpu()
            .build_ui_state(|ui, window: &mut Window| window.show(ui), window);
        let mut app = App {
            window,
            paths,
            _home: home,
        };
        let shoot = |app: &mut App, step: &str| {
            app.window.run_steps(3);
            let file = folder.join(format!("stress-{name}-{step}.png"));
            app.window.render().unwrap().save(file).unwrap();
        };
        app.window.run_steps(3);
        app.click("Stress test");
        shoot(&mut app, "1-choose");
        app.click("Continue");
        shoot(&mut app, "2-confirm");
        app.click("Start test");
        std::thread::sleep(Duration::from_secs(8));
        shoot(&mut app, "3-running");
        app.click("Stop now");
        app.wait_for("the end", |app| !app.sees("Stop now"));
        shoot(&mut app, "4-verdict");
    }
}
