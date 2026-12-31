//! `logs/processes.log` (1.2.5): every process the engine starts, one JSON line each.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use crate::clock;

pub fn record(home_root: &Path, kind: &str, argv: &[String], cwd: &str) {
    let line = serde_json::json!({
        "time": clock::now_ms(),
        "kind": kind,
        "argv": argv,
        "cwd": cwd,
    });
    append(home_root, "processes.log", &line);
}

/// Appends one JSON line to a file of `logs/`, rotated at 10 MB with five kept, like `app.log` (1.3).
pub fn append(home_root: &Path, name: &str, line: &serde_json::Value) {
    let dir = home_root.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(name);
    crate::files::rotate(&path, 10 * 1024 * 1024, 5);
    // One write per whole line: the engine's threads start processes at once, and a line
    // written in pieces interleaves with another's.
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}
