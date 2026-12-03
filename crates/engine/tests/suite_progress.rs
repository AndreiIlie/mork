// fac-697: a running suite's counts, read from its output a line at a time.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mork_core::queue::{failing, suite_log};
use mork_engine::jobs::suite_progress::{Output, Reader};
use mork_types::view::SuiteProgress;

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
    let failures = failing::read(output, &Default::default()).unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].test, "two");
    assert_eq!(failures[0].file, "mork-core tests/a.rs");
    let report = suite_log::told(output, "", "suite.out", Some(&failures));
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
    let failures = failing::read(output, &Default::default()).unwrap();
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
