//! `mork test`'s logs (fac-897): a run's whole output kept in a file of the seat's home, and its summary
//! printed in its place.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use mork_core::queue::suite_log::summary;

// In the seat's home, which outlives its turns and isn't shown among its outputs, as `io/` is.
const FOLDER: &str = "mork-test";

/// One run's log: its path, and the file this run writes and reads back through its own handle.
pub struct Log {
    path: PathBuf,
    file: File,
}

impl Log {
    /// A new log for a run of `kind`, its kind's last one removed first so that a run still going keeps
    /// writing its own file. `None`, said why, when the home can't hold it: the output then passes through.
    pub fn open(kind: &str) -> Option<Self> {
        match made(kind) {
            Ok(log) => Some(log),
            Err(e) => {
                eprintln!("mork test: no log in the seat's home ({e}): the whole output follows");
                None
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A handle for a child's stdout or stderr: both share this file's offset, as `>log 2>&1` does.
    pub fn stdio(&self) -> std::io::Result<Stdio> {
        self.file.try_clone().map(Stdio::from)
    }

    /// Writes `text` after what the log holds.
    pub fn write(&mut self, text: &str) -> std::io::Result<()> {
        self.file.write_all(text.as_bytes())
    }

    /// Prints the summary of what the log holds, a pass's when `passed`.
    pub fn tell(mut self, passed: bool) {
        let mut bytes = Vec::new();
        let read = self.file.seek(SeekFrom::Start(0)).and_then(|_| self.file.read_to_end(&mut bytes));
        if let Err(e) = read {
            eprintln!("mork test: couldn't read the log back: {e}");
        }
        print_summary(&String::from_utf8_lossy(&bytes), passed, &self.path);
    }
}

fn made(kind: &str) -> std::io::Result<Log> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or_else(|| std::io::Error::other("no HOME"))?;
    let dir = Path::new(&home).join(FOLDER);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{kind}.log"));
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    Ok(Log { path, file })
}

/// Prints the summary of the log at `path`, for a run resumed under another build.
pub fn tell_path(path: &Path, passed: bool) {
    match std::fs::read(path) {
        Ok(bytes) => print_summary(&String::from_utf8_lossy(&bytes), passed, path),
        Err(e) => eprintln!("mork test: couldn't read the log {}: {e}", path.display()),
    }
}

fn print_summary(whole: &str, passed: bool, path: &Path) {
    println!("{}", summary(whole, passed, &path.display().to_string()));
}
