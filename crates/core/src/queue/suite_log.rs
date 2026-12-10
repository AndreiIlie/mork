//! A failed suite's output as the train tells it (fac-144): what failed, read from its whole
//! output, before its tail, and where the whole of it is kept.

use mork_types::work::Failing;

/// Where a failed run's whole log is copied in each told card's clone (fac-164), from the clone's root.
pub const COPIES: &str = ".git/mork/suite-logs";

use super::failing::{XTASK, live_result};

const BLOCK: usize = 20;
const MOST: usize = 120;
// `mork test`'s last lines: a failure's verdict and failures section, a pass's result line (fac-897).
const FAILED_TAIL: usize = 30;
const PASSED_TAIL: usize = 5;

/// The run's output for its foreman: its `failing` tests by file, the `failures` read from its whole output with
/// their panic or error lines, then `tail` as the run kept it, then the path of its `log`.
pub fn told(failures: Failures, tail: &str, log: &str, failing: Option<&[Failing]>) -> String {
    report(failures.finish(), tail, log, failing)
}

/// `mork test`'s word on one run whose `whole` output is kept at `log` (fac-897): on a failure, what failed
/// and its last 30 lines; on a pass, its last 5. Output with no xtask line is read as one libtest or rustc run.
pub fn summary(whole: &str, passed: bool, log: &str) -> String {
    if passed {
        return report(Vec::new(), &last(whole, PASSED_TAIL), log, None);
    }
    let mut failures = Failures::new(!whole.lines().any(|l| l.starts_with(XTASK)));
    whole.lines().for_each(|l| failures.line(l));
    report(failures.finish(), &last(whole, FAILED_TAIL), log, None)
}

fn last(whole: &str, n: usize) -> String {
    let lines: Vec<&str> = whole.lines().collect();
    lines.get(lines.len().saturating_sub(n)..).unwrap_or_default().join("\n")
}

fn report(failed: Vec<String>, tail: &str, log: &str, failing: Option<&[Failing]>) -> String {
    let mut parts = Vec::new();
    if let Some(f) = failing.filter(|f| !f.is_empty()) {
        parts.push(super::failing::listed(f));
    }
    if !failed.is_empty() {
        parts.push(format!("What failed:\n{}", failed.join("\n")));
    }
    parts.push(format!("Its last lines:\n{tail}"));
    parts.push(format!("The full log: {log}"));
    parts.join("\n\n")
}

/// A failed run's failures with their panic or error lines, read from its output one line at a time
/// (fac-970); `plain` output, with no xtask line, is all one failed binary's.
pub struct Failures {
    plain: bool,
    in_failed: bool,
    kept: Kept,
    open: Option<Excerpt>,
    step: Step,
}

impl Failures {
    pub fn new(plain: bool) -> Self {
        Self { plain, in_failed: plain, kept: Kept::default(), open: None, step: Step::default() }
    }

    /// Reads one line of the output, in the order it was printed.
    pub fn line(&mut self, l: &str) {
        let said = l.strip_prefix(XTASK);
        // A test's result told as it landed is told again under its binary's verdict (fac-697).
        let step = said.filter(|s| live_result(s).is_none());
        if step.is_none() {
            self.step.gather(l);
        }
        if let Some(mut open) = self.open.take() {
            if !open.ends_at(l) {
                open.take(l, &mut self.kept);
                self.open = Some(open);
                return;
            }
            open.close(&mut self.kept);
        }
        match (said, step) {
            (_, Some(said)) => self.verdict(l, said),
            (None, None) => self.output(l),
            (Some(_), None) => {}
        }
    }

    // xtask prints a binary's verdict before its output but a step's after it, so a failed test is read below its
    // verdict and a step's errors above it, back to the step's start.
    fn verdict(&mut self, l: &str, said: &str) {
        let (opened, errors) = self.step.restart(said);
        self.in_failed = said.contains("FAILED");
        if self.in_failed {
            self.kept.push(l);
            let what = said.split(": FAILED").next().unwrap_or(said);
            if opened.as_deref() == Some(what) {
                self.kept.extend(errors);
            }
        }
    }

    fn output(&mut self, l: &str) {
        if !self.in_failed {
            return;
        }
        if l.starts_with("test ") && l.ends_with(" ... FAILED") {
            self.kept.push(l);
        } else if l.starts_with("---- ") && l.ends_with(" ----") {
            self.kept.push(l);
            self.open = Some(Excerpt { block: true, lines: 0 });
        } else if is_diagnostic(l, self.plain) {
            self.open = Some(Excerpt::under(l, &mut self.kept));
        }
    }

    // A run with many failures must still fit a builder's message: the full log has the rest.
    fn finish(mut self) -> Vec<String> {
        if let Some(open) = self.open.take() {
            open.close(&mut self.kept);
        }
        let Kept { mut lines, total } = self.kept;
        if total > MOST {
            lines.push(format!("(cut here: {} more lines of failures are in the full log)", total - MOST));
        }
        lines
    }
}

// The first `MOST` lines of what is told, and how many there are in all.
#[derive(Default)]
struct Kept {
    lines: Vec<String>,
    total: usize,
}

impl Kept {
    fn push(&mut self, l: &str) {
        if self.lines.len() < MOST {
            self.lines.push(l.to_owned());
        }
        self.total += 1;
    }

    fn extend(&mut self, more: Self) {
        let beyond = more.total - more.lines.len();
        more.lines.iter().for_each(|l| self.push(l));
        self.total += beyond;
    }
}

// The lines under way below a libtest `---- name ----` header (a `block`) or from a diagnostic on.
struct Excerpt {
    block: bool,
    lines: usize,
}

impl Excerpt {
    // An error's first line rarely says enough: rustc's span and a panic's message sit under it.
    fn under(first: &str, into: &mut Kept) -> Self {
        let mut open = Self { block: false, lines: 0 };
        open.take(first, into);
        open
    }

    // libtest gathers a test's panic in its stdout block, after every test's verdict line. A binary killed
    // mid-panic leaves no blank line: the next verdict or test line ends the excerpt (fac-144's round 1).
    fn ends_at(&self, l: &str) -> bool {
        if self.block {
            l.starts_with("---- ") || l == "failures:" || l.starts_with("test result:") || l.starts_with(XTASK)
        } else {
            l.trim().is_empty() || l.starts_with(XTASK) || l.starts_with("test ")
        }
    }

    fn take(&mut self, l: &str, into: &mut Kept) {
        if self.block && (l.trim().is_empty() || l.starts_with("note: run with `RUST_BACKTRACE")) {
            return;
        }
        self.lines += 1;
        if self.lines <= BLOCK {
            into.push(l);
        }
    }

    fn close(self, into: &mut Kept) {
        if self.lines > BLOCK {
            into.push("    (cut)");
        }
    }
}

// An xtask step under way: its opening line's words, and the errors its output printed since.
#[derive(Default)]
struct Step {
    opened: Option<String>,
    errors: Kept,
    open: Option<Excerpt>,
}

impl Step {
    fn gather(&mut self, l: &str) {
        if self.opened.is_none() {
            return;
        }
        if let Some(mut open) = self.open.take() {
            if !open.ends_at(l) {
                open.take(l, &mut self.errors);
                self.open = Some(open);
                return;
            }
            open.close(&mut self.errors);
        }
        if is_diagnostic(l, true) {
            self.open = Some(Excerpt::under(l, &mut self.errors));
        }
    }

    // Ends the step under way, giving its opening words and its errors; the line that `said` so opens the next.
    fn restart(&mut self, said: &str) -> (Option<String>, Kept) {
        if let Some(open) = self.open.take() {
            open.close(&mut self.errors);
        }
        (self.opened.replace(said.to_owned()), std::mem::take(&mut self.errors))
    }
}

fn is_diagnostic(line: &str, include_errors: bool) -> bool {
    line.contains("panicked at ") || include_errors && line.starts_with("error")
}
