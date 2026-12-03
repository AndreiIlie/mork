//! A failed suite's output as the train tells it (fac-144): what failed, read from its whole
//! output, before its tail, and where the whole of it is kept.

use mork_types::work::Failing;

/// Where a failed run's whole log is copied in each told card's clone (fac-164), from the clone's root.
pub const COPIES: &str = ".git/mork/suite-logs";

use super::failing::{XTASK, live_result};

// A run with many failures must still fit a builder's message: the full log has the rest.
const BLOCK: usize = 20;
const MOST: usize = 120;
// `mork test`'s last lines: a failure's verdict and failures section, a pass's result line (fac-897).
const FAILED_TAIL: usize = 30;
const PASSED_TAIL: usize = 5;

/// The run's output for its foreman: its `failing` tests by file, its failures with their panic or
/// error lines read from `whole`, then `tail` as the run kept it, then the path of its `log`.
pub fn told(whole: &str, tail: &str, log: &str, failing: Option<&[Failing]>) -> String {
    report(failures(whole, false), tail, log, failing)
}

/// `mork test`'s word on one run whose `whole` output is kept at `log` (fac-897): on a failure, what failed
/// and its last 30 lines; on a pass, its last 5. Output with no xtask line is read as one libtest or rustc run.
pub fn summary(whole: &str, passed: bool, log: &str) -> String {
    if passed {
        return report(Vec::new(), &last(whole, PASSED_TAIL), log, None);
    }
    let plain = !whole.lines().any(|l| l.starts_with(XTASK));
    report(failures(whole, plain), &last(whole, FAILED_TAIL), log, None)
}

fn last(whole: &str, n: usize) -> String {
    let lines: Vec<&str> = whole.lines().collect();
    lines.get(lines.len().saturating_sub(n)..).unwrap_or_default().join("\n")
}

fn report(mut failed: Vec<String>, tail: &str, log: &str, failing: Option<&[Failing]>) -> String {
    let mut parts = Vec::new();
    if let Some(f) = failing.filter(|f| !f.is_empty()) {
        parts.push(super::failing::listed(f));
    }
    if !failed.is_empty() {
        if failed.len() > MOST {
            let more = failed.len() - MOST;
            failed.truncate(MOST);
            failed.push(format!("(cut here: {more} more lines of failures are in the full log)"));
        }
        parts.push(format!("What failed:\n{}", failed.join("\n")));
    }
    parts.push(format!("Its last lines:\n{tail}"));
    parts.push(format!("The full log: {log}"));
    parts.join("\n\n")
}

// xtask prints a binary's verdict before its output but a step's after it, so a failed test is read below its
// verdict and a step's errors above it, back to the step's start; `plain` output is all one failed binary's.
fn failures(whole: &str, plain: bool) -> Vec<String> {
    let lines: Vec<&str> = whole.lines().collect();
    let (mut kept, mut start, mut in_failed) = (Vec::new(), None::<usize>, plain);
    let mut i = 0;
    while let Some(&l) = lines.get(i) {
        i += 1;
        if let Some(said) = l.strip_prefix(XTASK) {
            // A test's result told as it landed is told again under its binary's verdict (fac-697).
            if live_result(said).is_some() {
                continue;
            }
            in_failed = said.contains("FAILED");
            if in_failed {
                kept.push(l.to_owned());
                let what = said.split(": FAILED").next().unwrap_or(said);
                if let Some(s) = start.filter(|s| lines.get(*s).is_some_and(|x| x.strip_prefix(XTASK) == Some(what))) {
                    kept.extend(errors(lines.get(s + 1..i - 1).unwrap_or_default()));
                }
            }
            start = Some(i - 1);
        } else if in_failed && l.starts_with("test ") && l.ends_with(" ... FAILED") {
            kept.push(l.to_owned());
        } else if in_failed && l.starts_with("---- ") && l.ends_with(" ----") {
            let (block, used) = block(lines.get(i..).unwrap_or_default());
            kept.push(l.to_owned());
            kept.extend(block);
            i += used;
        } else if in_failed && is_diagnostic(l, plain) {
            let (said, used) = under(lines.get(i - 1..).unwrap_or_default());
            kept.extend(said);
            i += used - 1;
        }
    }
    kept
}

// libtest gathers a test's panic in its stdout block, after every test's verdict line.
fn block(rest: &[&str]) -> (Vec<String>, usize) {
    let end = rest
        .iter()
        .position(|l| {
            l.starts_with("---- ") || *l == "failures:" || l.starts_with("test result:") || l.starts_with(XTASK)
        })
        .unwrap_or(rest.len());
    let said =
        rest.iter().take(end).filter(|l| !l.trim().is_empty() && !l.starts_with("note: run with `RUST_BACKTRACE"));
    (cap(said.map(|l| (*l).to_owned()).collect()), end)
}

fn is_diagnostic(line: &str, include_errors: bool) -> bool {
    line.contains("panicked at ") || include_errors && line.starts_with("error")
}

// An error's first line rarely says enough: rustc's span and a panic's message sit under it.
fn errors(lines: &[&str]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut i = 0;
    while let Some(l) = lines.get(i) {
        if is_diagnostic(l, true) {
            let (said, used) = under(lines.get(i..).unwrap_or_default());
            kept.extend(said);
            i += used;
        } else {
            i += 1;
        }
    }
    kept
}

// A binary killed mid-panic leaves no blank line: the next verdict or test line ends the excerpt,
// else the next binary's verdict would be swallowed (fac-144's round 1).
fn under(rest: &[&str]) -> (Vec<String>, usize) {
    let n = rest.iter().skip(1).position(|x| x.trim().is_empty() || ends(x)).map_or(rest.len(), |p| p + 1);
    (cap(rest.iter().take(n).map(|x| (*x).to_owned()).collect()), n.max(1))
}

fn ends(l: &str) -> bool {
    l.starts_with(XTASK) || l.starts_with("test ")
}

fn cap(mut lines: Vec<String>) -> Vec<String> {
    if lines.len() > BLOCK {
        lines.truncate(BLOCK);
        lines.push("    (cut)".to_owned());
    }
    lines
}
