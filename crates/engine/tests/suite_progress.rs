// fac-697: a running suite's counts, read from its output a line at a time.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mork_core::queue::{failing, suite_log};
use mork_engine::jobs::suite_lines::{LINE, Lines};
use mork_engine::jobs::suite_progress::{Output, Reader};
use mork_types::view::SuiteProgress;
use mork_types::work::Failing;

fn failing_of(output: &str) -> Vec<Failing> {
    let packages = Default::default();
    let mut r = failing::Reader::new(&packages);
    output.lines().for_each(|l| r.line(l));
    r.finish().unwrap()
}

// What the train tells of a failed run's whole `output`, with no tail.
fn told(output: &str, failing: Option<&[Failing]>) -> String {
    let mut failures = suite_log::Failures::new(false);
    output.lines().for_each(|l| failures.line(l));
    suite_log::told(failures, "", "suite.out", failing)
}

// The `What failed` lines of a failed run's whole `output`.
fn what_failed(output: &str) -> Vec<String> {
    let report = told(output, None);
    let (what, _) = report.split_once("\n\nIts last lines:").unwrap();
    what.strip_prefix("What failed:\n").unwrap().lines().map(str::to_owned).collect()
}

fn read(output: &str) -> Option<SuiteProgress> {
    let mut r = Reader::default();
    for line in output.lines() {
        r.line(line);
    }
    r.progress()
}

#[test]
fn xtask_passes_add_their_counts_and_its_binaries_output_is_not_counted() {
    let output = "\
xtask: building the suite, with faults
xtask: the suite, with faults: 2 test binaries, 5 tests, 2 at a time
xtask: started mork-core tests/a.rs
xtask: mork-core tests/a.rs: test one ... ok
xtask: mork-core tests/a.rs: test two ... FAILED
xtask: mork-core tests/a.rs: test three ... ignored, needs a wall
xtask: mork-core tests/a.rs: FAILED, exit status: 101, in 0.3s

running 3 tests
test one ... ok
test two ... FAILED
test three ... ignored, needs a wall
xtask: building the suite, production-only
xtask: the production-only tests: 1 test binaries, 1 tests, 2 at a time
xtask: mork-app tests/m0_walled_turn.rs: test m0_production_build_refuses_a_partial_wall ... ok
";
    let want = SuiteProgress {
        passed: 3,
        failed: 1,
        total: Some(6),
        files: false,
        latest: Some("m0_production_build_refuses_a_partial_wall".into()),
    };
    assert_eq!(read(output), Some(want));
    let failures = failing_of(output);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].test, "two");
    assert_eq!(failures[0].file, "mork-core tests/a.rs");
    let report = told(output, Some(&failures));
    assert!(report.contains("test two ... FAILED"));
    assert!(!report.contains("xtask: mork-core tests/a.rs: test two"));
}

#[test]
fn a_plain_cargo_run_is_summed_up_with_its_failures_its_tail_and_its_log() {
    let failed = "\
   Compiling mork-core v0.1.0
     Running tests/a.rs (target/debug/deps/a-1)

running 2 tests
test one ... ok
test two ... FAILED

failures:

---- two stdout ----

thread 'two' panicked at crates/core/tests/a.rs:9:5:
assertion `left == right` failed
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

failures:
    two

test result: FAILED. 1 passed; 1 failed; 0 ignored

error: test failed, to rerun pass `-p mork-core --test a`
";
    let report = suite_log::summary(failed, false, "/h/mork-test/run.log");
    let (what, rest) = report.split_once("\n\nIts last lines:\n").unwrap();
    assert!(
        what.starts_with("What failed:\ntest two ... FAILED\n---- two stdout ----\nthread 'two' panicked"),
        "{what}"
    );
    assert!(what.contains("error: test failed, to rerun pass"), "{what}");
    assert!(!what.contains("test one") && !what.contains("RUST_BACKTRACE"), "{what}");
    assert!(rest.starts_with("Compiling mork-core") && rest.ends_with("\n\nThe full log: /h/mork-test/run.log"));

    let broken = "error[E0308]: mismatched types\n  --> a.rs:1:5\n   |\n\nwarning: unused\n";
    let report = suite_log::summary(broken, false, "log");
    assert!(report.starts_with("What failed:\nerror[E0308]: mismatched types\n  --> a.rs:1:5\n   |\n\n"), "{report}");
    assert!(!report.split("Its last lines").next().unwrap().contains("warning"), "{report}");

    let passed = (1..=9).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let report = suite_log::summary(&passed, true, "log");
    assert_eq!(report, "Its last lines:\nline 5\nline 6\nline 7\nline 8\nline 9\n\nThe full log: log");
}

#[test]
fn an_xtask_pass_without_its_count_leaves_the_whole_total_unknown() {
    let output = "\
xtask: the suite, with faults: 1 test binaries, 3 tests, 2 at a time
xtask: mork-core tests/a.rs: test one ... ok
xtask: the production-only tests: 1 test binaries, 2 at a time
";
    let got = read(output).unwrap();
    assert_eq!((got.passed, got.total), (1, None));
}

#[test]
fn jest_counts_test_files_once_and_gives_no_total() {
    let output = "\
> example@1.0.0 test:unit
PASS server/features/bills/bills-rules.test.js (5.2 s)
FAIL server/features/payees/payees-service.test.js
  ● payees › refuses a blank IBAN
PASS  unit  app/shared/money.test.js
Summary of all failing tests
FAIL server/features/payees/payees-service.test.js
Test Suites: 1 failed, 2 passed, 3 total
";
    let want = SuiteProgress {
        passed: 2,
        failed: 1,
        total: None,
        files: true,
        latest: Some("app/shared/money.test.js".into()),
    };
    assert_eq!(read(output), Some(want));
    let failures = failing_of(output);
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].file, "server/features/payees/payees-service.test.js");
    assert_eq!(failures[0].test, "payees › refuses a blank IBAN");
}

#[test]
fn output_no_reader_knows_gives_no_progress() {
    assert_eq!(read("Compiling foo v0.1.0\nrunning 3 tests\ntest a ... ok\n"), None);
    assert_eq!(read("xtask: building the suite, with faults\n"), None);
}

#[test]
fn a_suite_output_made_anew_after_the_install_is_read_from_its_start() {
    let dir = std::env::temp_dir().join(format!("mork-test-suite-progress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("suite.out");
    std::fs::write(&file, "added 1200 packages, and audited 1201 packages in 9s\nfound 0 vulnerabilities\n").unwrap();
    let mut out = Output::default();
    out.more(&dir);
    assert_eq!(out.progress(), None);
    std::fs::remove_file(&file).unwrap();
    let linked = dir.join("other.out");
    std::fs::write(&linked, "PASS linked.test.js\n").unwrap();
    std::os::unix::fs::symlink(&linked, &file).unwrap();
    out.more(&dir);
    assert_eq!(out.progress(), None);
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "PASS a.test.js\nFAIL b.test.js\n").unwrap();
    out.more(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.progress().map(|p| (p.passed, p.failed)), Some((1, 1)));
}

// fac-970: the output is split into lines without ever holding more than a line's first bytes.
#[test]
fn lines_come_once_and_whole_and_an_overlong_one_is_cut() {
    let mut got = Vec::new();
    let mut lines = Lines::default();
    let long = "x".repeat(20_000);
    for piece in ["first ha", "lf\r\n", &long, "\nafter\n", "bad \u{0} byte"] {
        lines.feed(piece.as_bytes(), &mut |l| got.push(l.to_owned()));
    }
    lines.feed(b" \xff\nunfinished", &mut |l| got.push(l.to_owned()));
    assert_eq!(got, ["first half", &long[..LINE], "after", "bad \u{0} byte \u{fffd}"]);
    lines.end(&mut |l| got.push(l.to_owned()));
    assert_eq!(got.last().unwrap(), "unfinished");
}

fn suite_out(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mork-test-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_tick_reads_a_bounded_piece_and_later_ticks_read_the_rest() {
    let dir = suite_out("suite-bounded");
    let line = |n: u32| format!("xtask: mork-core tests/a.rs: test a_long_enough_test_name_{n:08} ... ok\n");
    let whole: String = (0..20_000).map(line).collect();
    assert!(whole.len() > 1024 * 1024 && whole.len() < 2 * 1024 * 1024);
    std::fs::write(dir.join("suite.out"), &whole).unwrap();
    let mut out = Output::default();

    assert!(!out.more(&dir), "one tick read past its bound");
    let first = out.progress().unwrap().passed;
    assert!(first > 0 && first < 20_000, "{first}");
    assert!(out.more(&dir));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.progress(), read(&whole));
    assert_eq!(out.progress().unwrap().passed, 20_000);
}

#[test]
fn a_line_written_in_two_steps_is_counted_once_it_ends() {
    use std::io::Write;
    let dir = suite_out("suite-partial");
    let mut file = std::fs::File::create(dir.join("suite.out")).unwrap();
    let mut out = Output::default();
    file.write_all(b"xtask: mork-core tests/a.rs: test one ... ok\nxtask: mork-core tests/a.rs: test two").unwrap();
    assert!(out.more(&dir));
    assert_eq!(out.progress().unwrap().passed, 1);
    file.write_all(b" ... ok\n").unwrap();
    assert!(out.more(&dir));
    assert!(out.more(&dir));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.progress().unwrap().passed, 2);
}

#[test]
fn a_failed_steps_errors_follow_its_verdict_and_an_ok_steps_are_not_told() {
    let step = |verdict: &str| {
        format!(
            "xtask: rustfmt\nxtask: clippy\nwarning: unused\nerror: this is wrong\n  --> a.rs:1:5\n\n\
             error: could not compile\nxtask: clippy{verdict}\nxtask: audits\n"
        )
    };
    let failed = what_failed(&step(": FAILED, exit status: 101"));
    let want = [
        "xtask: clippy: FAILED, exit status: 101",
        "error: this is wrong",
        "  --> a.rs:1:5",
        "error: could not compile",
    ];
    assert_eq!(failed, want);
    assert!(!told(&step(""), None).contains("What failed"));
}

#[test]
fn a_long_panic_block_and_a_long_report_are_cut_with_their_counts() {
    let panic: String = (1..=30).map(|n| format!("panic line {n}\n")).collect();
    let output = format!("xtask: a b.rs: FAILED, exit status: 101\n---- t stdout ----\n{panic}\nfailures:\n    t\n");
    let failed = what_failed(&output);
    assert_eq!(failed.len(), 23, "{failed:?}");
    assert_eq!(failed[1..3], ["---- t stdout ----", "panic line 1"]);
    assert_eq!(failed[21..], ["panic line 20", "    (cut)"]);

    let tests: String = (1..=130).map(|n| format!("test t{n} ... FAILED\n")).collect();
    let failed = what_failed(&format!("xtask: a b.rs: FAILED, exit status: 101\n{tests}"));
    assert_eq!(failed.len(), 121);
    assert_eq!(failed[119..], ["test t119 ... FAILED", "(cut here: 11 more lines of failures are in the full log)"]);
}

#[test]
fn a_binary_killed_mid_panic_does_not_swallow_the_next_verdict() {
    let output = "\
xtask: a b.rs: FAILED, signal: 9, in 0.1s
thread 'one' panicked at a.rs:1:1:
boom
xtask: c d.rs: FAILED, exit status: 101, in 0.2s
test two ... FAILED
";
    let want = [
        "xtask: a b.rs: FAILED, signal: 9, in 0.1s",
        "thread 'one' panicked at a.rs:1:1:",
        "boom",
        "xtask: c d.rs: FAILED, exit status: 101, in 0.2s",
        "test two ... FAILED",
    ];
    assert_eq!(what_failed(output), want);
}
