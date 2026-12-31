//! A failed suite's output as the train tells it (fac-144): what failed, read from its whole
//! output, before its tail, and where the whole of it is kept.

use mork_types::work::Failing;

/// Where a failed run's whole log is copied in each told card's clone (fac-164), from the clone's root.
pub const COPIES: &str = ".git/mork/suite-logs";

/// Where it is put in a card's `work/` folder instead when the run's own clone went with its container.
pub const BESIDE: &str = "suite-logs";

/// The copy of that job's log, from the clone's root.
pub fn copy(job: &str) -> String {
    format!("{COPIES}/{job}.out")
}

/// The run's output for its foreman: its `failing` tests by file, then `tail` as the run kept it, then the path of
/// its `log`.
pub fn told(tail: &str, log: &str, failing: Option<&[Failing]>) -> String {
    let mut parts = Vec::new();
    if let Some(f) = failing.filter(|f| !f.is_empty()) {
        parts.push(super::failing::listed(f));
    }
    parts.push(format!("Its last lines:\n{tail}"));
    parts.push(format!("The full log: {log}"));
    parts.join("\n\n")
}
