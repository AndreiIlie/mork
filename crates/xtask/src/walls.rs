//! fac-65: the merge train runs the suite in two phases. Walled, no inner wall can start: each
//! wall test skips and its binary records its name; unwalled, those tests alone run again.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::suite::Binary;

/// The train's phase, set by the engine on its run of Mork's own suite.
pub const PHASE: &str = "MORK_TRAIN_PHASE";
/// The file a test binary of the walled phase records its skipped wall tests in.
pub const RECORD: &str = "MORK_WALL_TESTS";

/// A phase of the train's run of the suite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Inside the train's wall: the whole suite, its wall tests recorded as they skip.
    Walled,
    /// Outside every wall, after the walled phase passed: the recorded wall tests alone.
    Unwalled,
}

/// The phase `MORK_TRAIN_PHASE` names, an error for a name it can't be. None is an older engine's
/// train, or no train: the suite runs once as before, until fac-123 refuses it after fac-65's reload.
pub fn phase() -> Result<Option<Phase>, String> {
    let Some(val) = std::env::var_os(PHASE) else {
        return Ok(None);
    };
    match val.to_str() {
        Some("") => Ok(None),
        Some("walled") => Ok(Some(Phase::Walled)),
        Some("unwalled") => Ok(Some(Phase::Unwalled)),
        Some(other) => Err(format!("{PHASE}={other}: the train's phase is walled or unwalled")),
        None => Err(format!("{PHASE} is not valid UTF-8: the train's phase is walled or unwalled")),
    }
}

/// Where the walled phase's records are: in the candidate's target folder, which git ignores.
pub fn records(root: &Path) -> PathBuf {
    root.join("target/wall-tests")
}

/// The records' folder, emptied as the walled phase starts: a record is this run's alone.
pub fn fresh(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// The pass that builds the whole workspace with `faults`, for a record's name.
pub const FAULTS: &str = "faults";
/// The production-only pass, for a record's name.
pub const PRODUCTION: &str = "production";

// One file per pass and test binary, by the binary's name: a rebuild under other RUSTFLAGS changes the hash in
// its program's file name, and both passes build the app's wall tests (fac-970).
fn record_of(dir: &Path, pass: &str, b: &Binary) -> PathBuf {
    dir.join(format!("{pass} {}", b.name.replace('%', "%25").replace('/', "%2F")))
}

/// The walled phase's binaries of `pass`, each told the file it records its skipped wall tests in.
pub fn record(binaries: &mut [Binary], dir: &Path, pass: &str) {
    for b in binaries {
        let file = record_of(dir, pass, b).display().to_string();
        b.env.push((RECORD.to_owned(), file));
    }
}

/// Selects the tests `pass` recorded by exact name; missing folders, unreadable records or absent tests fail.
/// Otherwise an empty libtest selection could certify assertions that never ran (fac-65).
pub fn rerun(binaries: Vec<Binary>, dir: &Path, pass: &str) -> Result<Vec<Binary>, String> {
    if !dir.is_dir() {
        return Err(format!("{} is missing: the walled phase recorded nothing", dir.display()));
    }
    let mut out = Vec::new();
    for mut b in binaries {
        let file = record_of(dir, pass, &b);
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}: its wall tests' record can't be read", file.display())),
        };
        let names: BTreeSet<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if names.is_empty() {
            continue;
        }
        // An `--exact` name that matches no test runs nothing, and its binary still passes.
        let listed = crate::suite::listed(&b)?;
        if let Some(gone) = names.iter().find(|n| !listed.contains(**n)) {
            return Err(format!("{}: {gone} was recorded, and the rebuilt binary has no such test", b.name));
        }
        b.args = std::iter::once("--exact").chain(names).map(str::to_owned).collect();
        // MORK_UNWALLED=1 from the project's test command would skip these tests again.
        b.env.push(("MORK_UNWALLED".to_owned(), "0".to_owned()));
        out.push(b);
    }
    Ok(out)
}

/// How many wall tests the unwalled phase's binaries run, each by its exact name.
pub fn named(binaries: &[Binary]) -> usize {
    binaries.iter().map(|b| b.args.iter().filter(|a| *a != "--exact").count()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(name: &str, program: &str) -> Binary {
        Binary { name: name.into(), program: program.into(), args: Vec::new(), dir: PathBuf::new(), env: Vec::new() }
    }

    #[test]
    fn a_record_is_named_by_its_pass_and_binary_whatever_its_programs_hash() {
        let dir = Path::new("/c/target/wall-tests");
        let first = binary("mork-app tests/t1_walls.rs", "/c/target/debug/deps/t1_walls-0a1b");
        let rebuilt = binary("mork-app tests/t1_walls.rs", "/c/target/debug/deps/t1_walls-9f8e");

        let record = record_of(dir, FAULTS, &first);
        assert_eq!(record, record_of(dir, FAULTS, &rebuilt));
        assert_ne!(record, record_of(dir, PRODUCTION, &first));
        assert_eq!(record.parent(), Some(dir));
        assert_ne!(record, record_of(dir, FAULTS, &binary("mork-app tests%2Ft1_walls.rs", "/c/t")));
    }
}
