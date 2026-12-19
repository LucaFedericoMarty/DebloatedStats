//! Unpacks a saved copy of a PC's sensor files into a temporary folder.

use ds_core::reading::{Provider, Reading, SensorId, SensorInfo};
use ds_platform::linux::LinuxProvider;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::rc::Rc;
use tempfile::TempDir;

pub const INTEL_AMD: &str = include_str!("../fixtures/i5-12400f-rx6600.txt");

pub struct Fixture {
    dir: Rc<TempDir>,
}

impl Fixture {
    pub fn new(manifest: &str) -> Self {
        let fixture = Fixture {
            dir: Rc::new(tempfile::tempdir().unwrap()),
        };
        for line in manifest.lines() {
            let mut fields = line.splitn(3, '\t');
            let kind = fields.next().unwrap();
            let path = fields.next().unwrap();
            let payload = fields.next().unwrap_or_default();
            match kind {
                "f" => fixture.write(path, payload.replace("\\n", "\n")),
                "b" => fixture.write(path, unhex(payload)),
                "l" => {
                    let at = fixture.path(path);
                    fs::create_dir_all(at.parent().unwrap()).unwrap();
                    symlink(payload, at).unwrap();
                }
                "d" => {
                    fixture.write(path, "0\n");
                    fixture.deny(path);
                }
                other => panic!("unknown fixture entry {other:?}"),
            }
        }
        fixture
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let at = self.path(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, content).unwrap();
    }

    #[allow(dead_code)] // Each test file uses a different part of this module.
    pub fn remove(&self, path: &str) {
        fs::remove_file(self.path(path)).unwrap();
    }

    #[allow(dead_code)]
    pub fn deny(&self, path: &str) {
        fs::set_permissions(self.path(path), fs::Permissions::from_mode(0o000)).unwrap();
    }

    #[allow(dead_code)] // Each test file uses a different part of this module.
    pub fn allow(&self, path: &str) {
        fs::set_permissions(self.path(path), fs::Permissions::from_mode(0o644)).unwrap();
    }

    /// Discover the sensors without reading them yet.
    pub fn start(&self) -> Running {
        let mut provider = LinuxProvider::new(self.dir.path().to_path_buf());
        let sensors = provider.discover();
        Running {
            provider,
            sensors,
            _dir: self.dir.clone(),
        }
    }
}

pub struct Running {
    provider: LinuxProvider,
    pub sensors: Vec<SensorInfo>,
    /// Keeps the files alive for as long as the provider reads them.
    _dir: Rc<TempDir>,
}

impl Running {
    pub fn info(&self, id: &str) -> &SensorInfo {
        self.sensors
            .iter()
            .find(|s| s.id.0 == id)
            .unwrap_or_else(|| panic!("no sensor {id:?} in {:#?}", self.ids()))
    }

    pub fn ids(&self) -> Vec<&str> {
        self.sensors.iter().map(|s| s.id.0.as_str()).collect()
    }

    pub fn sample(&mut self) -> Readings {
        Readings(self.provider.sample())
    }
}

#[derive(Debug)]
pub struct Readings(pub Vec<(SensorId, Reading)>);

impl Readings {
    pub fn get(&self, id: &str) -> &Reading {
        self.0
            .iter()
            .find(|(i, _)| i.0 == id)
            .map(|(_, r)| r)
            .unwrap_or_else(|| panic!("no reading {id:?}"))
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}
