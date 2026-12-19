//! Clicks through the real window, with made-up sensors.

use debloatedstats::paths::Paths;
use debloatedstats::ui::{TestBench, Window};
use ds_core::reading::{Component, Kind, Provider, Reading, SensorId, SensorInfo};
use ds_core::settings::Settings;
use ds_core::theme::Theme;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct Fake;

impl Provider for Fake {
    fn discover(&mut self) -> Vec<SensorInfo> {
        let cpu = |id: &str| SensorInfo::new(Component::Cpu, "cpu", "Core i5", id.into());
        vec![
            cpu("temp")
                .measures(Kind::Temperature, "Package")
                .primary(true)
                .critical(Some(100.0)),
            cpu("power").measures(Kind::Power, "Power").primary(true),
            cpu("hidden").measures(Kind::Clock, "Core 0 clock"),
        ]
    }

    fn sample(&mut self) -> Vec<(SensorId, Reading)> {
        vec![
            (SensorId("temp".into()), Reading::Value(41.0)),
            (SensorId("power".into()), Reading::NeedsPermission),
            (SensorId("hidden".into()), Reading::Value(800.0)),
        ]
    }
}

struct App {
    window: Harness<'static, Window>,
    paths: Paths,
    _home: TempDir,
}

impl App {
    fn open() -> App {
        App::open_with(|_| {}, [960.0, 640.0])
    }

    fn open_with(prepare: impl FnOnce(&Paths), size: [f32; 2]) -> App {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: home.path().join("config"),
            data: home.path().join("data"),
        };
        std::fs::create_dir_all(&paths.config).unwrap();
        prepare(&paths);
        let window = Window::new(Box::new(Fake), TestBench::real(), paths.clone(), || {});
        let deadline = Instant::now() + Duration::from_secs(5);
        while !window.ready() {
            assert!(Instant::now() < deadline, "no readings arrived");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut window = Harness::builder()
            .with_size(size)
            .build_ui_state(|ui, window: &mut Window| window.show(ui), window);
        window.run();
        App {
            window,
            paths,
            _home: home,
        }
    }

    fn click(&mut self, label: &str) {
        self.window.get_by_label(label).click();
        self.window.run();
    }

    fn sees(&self, label: &str) -> bool {
        self.window.query_all_by_label(label).next().is_some()
    }

    fn saved(&self) -> Settings {
        Settings::load(&self.paths.settings()).0
    }
}

#[test]
fn shows_the_main_readings_and_why_one_is_missing() {
    let app = App::open();
    for text in [
        "CPU",
        "Core i5",
        "Package",
        "41.0 °C",
        "Power",
        "needs permission",
    ] {
        assert!(app.sees(text), "{text}");
    }
    assert!(!app.sees("Core 0 clock"));
}

#[test]
fn choosing_a_reading_shows_it_and_is_remembered() {
    let mut app = App::open();
    app.click("Settings");
    app.click("Core 0 clock");
    app.click("Readings");
    assert!(app.sees("800 MHz"));
    let shown = app.saved().shown.unwrap();
    assert_eq!(
        shown,
        ["temp", "power", "hidden"].map(|s| SensorId(s.into()))
    );
}

#[test]
fn a_whole_component_can_be_hidden_and_shown() {
    let mut app = App::open();
    app.click("Settings");
    app.click("CPU: Core i5");
    app.click("Readings");
    assert!(app.sees("Nothing to show. Choose readings in Settings."));
    app.click("Settings");
    app.click("CPU: Core i5");
    app.click("Readings");
    assert!(app.sees("41.0 °C"));
}

#[test]
fn compact_mode_still_shows_the_readings_and_is_remembered() {
    let mut app = App::open();
    app.click("Compact");
    assert!(app.sees("41.0 °C"));
    assert!(app.saved().compact);
    app.click("Full");
    assert!(!app.saved().compact);
}

#[test]
fn changing_a_built_in_theme_makes_a_copy() {
    let mut app = App::open();
    app.click("Settings");
    app.click("Show graphs");
    assert_eq!(app.saved().theme, "My theme");
    let saved = Theme::load(&app.paths.themes(), "My theme").0;
    assert_eq!(
        saved,
        Theme {
            graphs: false,
            ..Theme::dark()
        }
    );
    app.click("Show graphs");
    assert!(Theme::load(&app.paths.themes(), "My theme").0.graphs);
    assert_eq!(Theme::names(&app.paths.themes()).len(), 3, "only one copy");
}

#[test]
fn a_damaged_settings_file_is_explained_once() {
    let mut app = App::open_with(
        |paths| std::fs::write(paths.settings(), "not = [valid").unwrap(),
        [960.0, 640.0],
    );
    assert!(app.window.query_by_label_contains("damaged").is_some());
    assert!(app.sees("41.0 °C"));
    app.click("OK");
    assert!(app.window.query_by_label_contains("damaged").is_none());
}

#[test]
fn editing_after_a_damaged_theme_does_not_overwrite_it() {
    let mut app = App::open_with(
        |paths| {
            std::fs::create_dir_all(paths.themes()).unwrap();
            std::fs::write(paths.themes().join("mine.toml"), "text = \"oops\"").unwrap();
            let settings = Settings {
                theme: "mine".into(),
                ..Settings::default()
            };
            settings.save(&paths.settings()).unwrap();
        },
        [960.0, 640.0],
    );
    app.click("Settings");
    app.click("Show graphs");
    assert_eq!(app.saved().theme, "My theme");
    let untouched = std::fs::read_to_string(app.paths.themes().join("mine.toml")).unwrap();
    assert_eq!(untouched, "text = \"oops\"");
}

#[test]
fn every_screen_works_at_awkward_sizes_and_text_sizes() {
    for size in [[320.0, 240.0], [380.0, 640.0], [2560.0, 1440.0]] {
        for text_size in [8.0, 40.0] {
            for compact in [false, true] {
                let mut app = App::open_with(
                    |paths| {
                        let theme = Theme {
                            text_size,
                            ..Theme::light()
                        };
                        theme.save(&paths.themes(), "test").unwrap();
                        let settings = Settings {
                            compact,
                            theme: "test".into(),
                            ..Settings::default()
                        };
                        settings.save(&paths.settings()).unwrap();
                    },
                    size,
                );
                assert!(app.sees("41.0 °C"), "{size:?} {text_size} {compact}");
                app.click("Settings");
                app.click("Readings");
            }
        }
    }
}

/// Draws the window with this PC's sensors, to look at it. Run it with
/// `DS_SHOTS=<folder> cargo test -p debloatedstats --test window -- --ignored`.
#[test]
#[ignore = "only for looking at the result"]
fn screenshots() {
    let folder = std::path::PathBuf::from(std::env::var("DS_SHOTS").unwrap());
    for (name, theme, compact, tab, size) in [
        ("full", "dark", false, "Readings", [960.0, 640.0]),
        ("compact", "dark", true, "Readings", [380.0, 640.0]),
        ("light", "light", false, "Readings", [960.0, 640.0]),
        ("settings", "dark", false, "Settings", [960.0, 900.0]),
        (
            "settings-compact",
            "light",
            true,
            "Settings",
            [380.0, 640.0],
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: home.path().join("config"),
            data: home.path().join("data"),
        };
        let settings = Settings {
            compact,
            theme: theme.into(),
            refresh: 0.5,
            ..Settings::default()
        };
        settings.save(&paths.settings()).unwrap();
        let window = Window::new(ds_platform::provider(), TestBench::real(), paths, || {});
        std::thread::sleep(Duration::from_secs(8));
        let mut window = Harness::builder()
            .with_size(size)
            .wgpu()
            .build_ui_state(|ui, window: &mut Window| window.show(ui), window);
        window.run();
        window.get_by_label(tab).click();
        window.run();
        window
            .render()
            .unwrap()
            .save(folder.join(format!("{name}.png")))
            .unwrap();
    }
}
