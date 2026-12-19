//! Reading small system files and turning failures into honest readings.

use ds_core::reading::Reading;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

pub fn read_text(path: &Path) -> io::Result<String> {
    Ok(fs::read_to_string(path)?.trim().to_string())
}

pub fn read_number(path: &Path) -> io::Result<f64> {
    let text = read_text(path)?;
    text.parse()
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, format!("not a number: {text:?}")))
}

pub fn failure(error: &io::Error) -> Reading {
    match error.kind() {
        ErrorKind::PermissionDenied => Reading::NeedsPermission,
        _ => Reading::Error(error.to_string()),
    }
}

/// Reads a number and divides it, for files that use milli- or micro-units.
pub fn read_scaled(path: &Path, divisor: f64) -> Reading {
    match read_number(path) {
        Ok(n) => Reading::Value(n / divisor),
        Err(e) => failure(&e),
    }
}

/// Entries of a folder, sorted by name. A missing folder has none.
pub fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

pub fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
}

/// The number in a name such as `cpu12`, if the rest is exactly `prefix`.
pub fn numbered(path: &Path, prefix: &str) -> Option<u32> {
    file_name(path).strip_prefix(prefix)?.parse().ok()
}
