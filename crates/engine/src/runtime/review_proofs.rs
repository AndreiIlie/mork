// A review that ran on the host left proofs in its clone, and a later round in a container still reads them.
// Agent-written paths are reached beneath their clones without following symlinks (R9).

use std::fs::File;
use std::io::{self, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

// What a review clone's proofs can make the engine read, as a turn's findings can.
use mork_core::reviews::registry::{BYTES, ENTRIES, LEVELS as DEPTH};
use mork_core::reviews::verdict::proofs_round;
use mork_types::CardId;

// What a review clone keeps through its rounds, its proofs among it.
const KEPT: &str = ".git/mork";

/// Removes the clone, keeping its whole `.git/mork/` for a review a later head reopens (fac-416).
/// Failed moves leave the folder at its last name for the next try.
pub(super) fn remove_clone(dir: &Path, aside: &Path, keep: bool) -> io::Result<()> {
    let kept = keep && set_aside(dir, aside)?;
    std::fs::remove_dir_all(dir).or_else(absent)?;
    if !keep {
        return std::fs::remove_dir_all(aside).or_else(absent);
    }
    if kept {
        std::fs::create_dir(dir)?;
        put_back(dir, aside)?;
    }
    Ok(())
}

fn set_aside(dir: &Path, aside: &Path) -> io::Result<bool> {
    let (base, name) = location(aside)?;
    let (saved, present) = (folder_at(base, name)?, folder_at(dir, Path::new(KEPT))?);
    if saved && present {
        return Err(io::Error::other(format!("both {} and {} exist", aside.display(), dir.join(KEPT).display())));
    }
    if present {
        let (root, rel) = location(base)?;
        mork_sys::mkdir_beneath(root, rel)?;
        mork_sys::move_dir_beneath(dir, Path::new(KEPT), base, name)?;
    }
    Ok(saved || present)
}

fn put_back(dir: &Path, aside: &Path) -> io::Result<()> {
    let (base, name) = location(aside)?;
    if !folder_at(base, name)? {
        return Ok(());
    }
    mork_sys::mkdir_beneath(dir, Path::new(".git"))?;
    mork_sys::move_dir_beneath(base, name, dir, Path::new(KEPT))
}

fn folder_at(root: &Path, rel: &Path) -> io::Result<bool> {
    match mork_sys::open_beneath(root, rel) {
        Ok(dir) if dir.metadata()?.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::other(format!("{} isn't a folder", root.join(rel).display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn location(path: &Path) -> io::Result<(&Path, &Path)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "no folder name");
    Ok((path.parent().ok_or_else(invalid)?, Path::new(path.file_name().ok_or_else(invalid)?)))
}

fn absent(e: io::Error) -> io::Result<()> {
    if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) }
}

pub(super) struct Proof {
    pub(super) rel: PathBuf,
    pub(super) bytes: Vec<u8>,
    pub(super) exec: bool,
}

pub(super) struct HostRound {
    pub(super) proofs: Vec<Proof>,
    pub(super) skipped: Vec<PathBuf>,
    pub(super) problem: Option<String>,
}

impl HostRound {
    pub(super) fn has_any(&self) -> bool {
        !self.proofs.is_empty() || !self.skipped.is_empty() || self.problem.is_some()
    }
}

/// Reads saved host proofs for `round` of `card`, checking the review's clone first and any set-aside folder second.
pub(super) fn gather_host_round(home: &crate::paths::Home, card: &CardId, round: u32) -> HostRound {
    let from_scan = |scan: Scan<'_>| HostRound { proofs: scan.found, skipped: scan.skipped, problem: scan.problem };
    match gather_in(&home.clones().join(card.as_str()), Path::new(&proofs_round(round)), (DEPTH - 1, ENTRIES - 1)) {
        Ok(scan) => {
            let round = from_scan(scan);
            if round.has_any() {
                return round;
            }
        }
        Err(e) => return HostRound { proofs: Vec::new(), skipped: Vec::new(), problem: Some(e.to_string()) },
    }
    let aside = home.proofs().join(card.as_str());
    let rel = PathBuf::from(format!("proofs/round-{round}"));
    match gather_in(&aside, &rel, (DEPTH - 1, ENTRIES - 1)) {
        Ok(scan) => from_scan(scan),
        Err(e) => HostRound { proofs: Vec::new(), skipped: Vec::new(), problem: Some(e.to_string()) },
    }
}

// What reading a proofs folder leaves: the files found, what is left to read, and the first thing that kept
// a file or folder from being read whole.
struct Scan<'a> {
    from: &'a Path,
    root: PathBuf,
    entries: usize,
    bytes: u64,
    problem: Option<String>,
    skipped: Vec<PathBuf>,
    found: Vec<Proof>,
}

fn gather_in<'a>(from: &'a Path, root: &Path, (depth, entries): (usize, usize)) -> io::Result<Scan<'a>> {
    let mut scan = Scan {
        from,
        root: root.to_path_buf(),
        entries,
        bytes: BYTES,
        problem: None,
        skipped: Vec::new(),
        found: Vec::new(),
    };
    let dir = match mork_sys::open_beneath(from, root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(scan),
        Err(e) => return Err(e),
    };
    if dir.metadata()?.is_dir() {
        scan.walk(&dir, Path::new(""), depth);
    } else {
        scan.problem = Some(format!("{} isn't a folder", root.display()));
    }
    Ok(scan)
}

impl Scan<'_> {
    fn fail(&mut self, why: String) {
        self.problem.get_or_insert(why);
    }

    // The regular files in the open folder `dir`, at `rel` under the root, down to `depth` folders:
    // each folder read through its descriptor, a symlink or anything else skipped.
    fn walk(&mut self, dir: &File, rel: &Path, depth: usize) {
        let entries = match mork_sys::read_dir_of(dir) {
            Ok(entries) => entries,
            Err(e) => return self.fail(format!("{} couldn't be listed: {e}", rel.display())),
        };
        for e in entries {
            let Some(left) = self.entries.checked_sub(1) else {
                return self.fail(format!("more than {ENTRIES} entries"));
            };
            self.entries = left;
            let Ok(e) = e else { return self.fail(format!("{} couldn't be listed", rel.display())) };
            let rel = rel.join(e.file_name());
            let Ok(meta) = e.metadata() else {
                self.fail(format!("{} couldn't be read", rel.display()));
                continue;
            };
            if meta.is_dir() {
                self.enter(dir, &rel, &e.file_name(), depth);
            } else if meta.is_file() {
                self.read(rel);
            } else {
                self.skipped.push(rel);
            }
        }
    }

    fn enter(&mut self, dir: &File, rel: &Path, name: &std::ffi::OsStr, depth: usize) {
        if depth <= 1 {
            return self.fail(format!("{} is nested deeper than {DEPTH} folders", rel.display()));
        }
        match mork_sys::open_dir_beneath(dir, Path::new(name)) {
            Ok(sub) => self.walk(&sub, rel, depth - 1),
            Err(e) => self.fail(format!("{} couldn't be opened: {e}", rel.display())),
        }
    }

    // The file as it is when opened, still a regular file and within the bytes left.
    fn read(&mut self, rel: PathBuf) {
        let file = match mork_sys::open_beneath(self.from, &self.root.join(&rel)) {
            Ok(file) => file,
            Err(e) => return self.fail(format!("{} couldn't be opened: {e}", rel.display())),
        };
        let Some(meta) = file.metadata().ok().filter(|m| m.is_file()) else {
            return self.fail(format!("{} changed as it was read", rel.display()));
        };
        if meta.len() > self.bytes {
            return self.fail(format!("more than {BYTES} bytes, at {}", rel.display()));
        }
        let mut bytes = Vec::new();
        if let Err(e) = file.take(meta.len()).read_to_end(&mut bytes) {
            return self.fail(format!("{} couldn't be read: {e}", rel.display()));
        }
        self.bytes = self.bytes.saturating_sub(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        self.found.push(Proof { rel, bytes, exec: meta.permissions().mode() & 0o111 != 0 });
    }
}
