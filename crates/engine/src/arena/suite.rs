//! An Arena side's suite output, read for its match (fac-836): its test count when the runner gave one, its failing
//! tests as `file · test` rows, and its last lines when it failed naming none.

use std::collections::BTreeMap;

use mork_core::queue::failing;

/// How many of a failed suite's last lines stand in for its failing tests when none could be read.
pub const TAIL: usize = 20;

/// What a suite's whole output says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub failures: Vec<String>,
    pub tail: Vec<String>,
    pub tests: Option<u64>,
}

/// Reads `whole`, a suite's output, `failed` when it exited other than 0; `packages` gives each Rust package's
/// folder, for a failing binary's file.
pub fn read(whole: &str, packages: &BTreeMap<String, String>, failed: bool) -> Read {
    let mut counted = crate::jobs::suite_progress::Reader::default();
    for line in whole.lines() {
        counted.line(line);
    }
    let tests = counted.progress().and_then(|p| p.total).map(u64::from);
    if !failed {
        return Read { tests, ..Read::default() };
    }
    let named = failing::read(whole, packages).unwrap_or_default();
    let failures: Vec<String> = named.iter().map(|f| format!("{} · {}", f.file, f.test)).collect();
    let tail = if failures.is_empty() { last_lines(whole) } else { Vec::new() };
    Read { failures, tail, tests }
}

// Its last lines that say something, without terminal colours.
fn last_lines(whole: &str) -> Vec<String> {
    let plain = failing::unstyled(whole);
    let said: Vec<&str> = plain.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    said[said.len().saturating_sub(TAIL)..].iter().map(|l| (*l).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packages() -> BTreeMap<String, String> {
        BTreeMap::from([("mork-core".to_owned(), "crates/core".to_owned())])
    }

    #[test]
    fn a_passed_xtask_suite_gives_its_count_and_no_rows() {
        let out = "xtask: faults: 2 test binaries, 12 tests, 4 at a time\n\
                   xtask: mork-core tests/arena.rs: test a ... ok\n\
                   xtask: production: 1 test binaries, 3 tests, 4 at a time\n";
        assert_eq!(read(out, &packages(), false), Read { tests: Some(15), ..Read::default() });
    }

    #[test]
    fn a_failed_xtask_suite_names_its_failing_tests_by_file_with_its_count() {
        let out = "xtask: faults: 1 test binaries, 7 tests, 4 at a time\n\
                   xtask: mork-core tests/arena.rs: test usage::filters ... FAILED\n\
                   xtask: mork-core tests/arena.rs: FAILED\n\
                   test usage::filters ... FAILED\n";
        let r = read(out, &packages(), true);
        assert_eq!(r.failures, vec!["crates/core/tests/arena.rs · usage::filters".to_owned()]);
        assert_eq!((r.tail.len(), r.tests), (0, Some(7)));
    }

    #[test]
    fn a_failed_suite_whose_tests_cant_be_read_gives_its_last_lines_and_no_count() {
        let lines: Vec<String> = (1..=30).map(|n| format!("\u{1b}[31mline {n}\u{1b}[0m")).collect();
        let out = format!("{}\n\n", lines.join("\n"));
        let r = read(&out, &packages(), true);
        let last: Vec<String> = (11..=30).map(|n| format!("line {n}")).collect();
        assert_eq!(r, Read { failures: Vec::new(), tail: last, tests: None });
    }

    #[test]
    fn a_jest_suite_names_its_failing_tests_and_gives_no_count() {
        let out = "FAIL web/src/Usage.test.ts\n  \u{25cf} Usage \u{203a} filters by project\n\n\
                   Tests: 1 failed, 9 passed, 10 total\nTest Suites: 1 failed, 1 total\n";
        let r = read(out, &BTreeMap::new(), true);
        assert_eq!(r.failures, vec!["web/src/Usage.test.ts · Usage \u{203a} filters by project".to_owned()]);
        assert_eq!(r.tests, None);
    }
}
