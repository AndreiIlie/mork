// What makes a candidate's run no verdict on its code (decision 14): a checkout that changed around it, or a
// suite or an install that couldn't run.

use mork_types::Sha;
use mork_types::work::{CheckRun, FinalRun};

use crate::decide::Ctx;
use crate::lifecycle::gates::Found;

// The suite's last lines, joined, for a red ask.
fn tail(output: &str) -> String {
    let last: Vec<&str> = output.lines().rev().take(5).collect();
    last.into_iter().rev().collect::<Vec<_>>().join(" / ")
}

fn listed<'a>(project: &str, ctx: Ctx<'a>) -> &'a [u8] {
    ctx.config.projects.get(project).map(|x| x.infra_exits.as_slice()).unwrap_or_default()
}

// What a shell exits with once a hangup, an interrupt, a quit, a kill or a termination ended the command it ran. A crash's
// own exits (134, 139) are left out: the code may have earned them.
const SHELL_ENDED: [i32; 5] = [129, 130, 131, 137, 143];

/// Whether a plain checks command's exit is no result for the code: it couldn't run, or may have been ended from outside.
pub fn no_result(exit: i32, infra_exits: &[u8]) -> bool {
    matches!(exit, 126 | 127)
        || SHELL_ENDED.contains(&exit)
        || u8::try_from(exit).is_ok_and(|e| infra_exits.contains(&e))
}

// A plain checks command's result by its exit alone. A held one names what was seen, never a cause.
pub(crate) fn plain(run: &CheckRun, project: &str, ctx: Ctx<'_>) -> Result<Found, String> {
    let seen = match (run.exit, run.signal) {
        (Some(0), _) => return Ok(Found::Passed),
        (Some(code), _) if !no_result(code, listed(project, ctx)) => return Ok(Found::Failed(code)),
        (Some(code), _) => format!("exit {code} is held as no result for the code"),
        (None, Some(signal)) => format!("signal {signal} ended them"),
        (None, None) => "they ended with no exit".to_owned(),
    };
    Err(match &run.failure_output {
        Some(words) => format!("{seen}: {}", tail(words)),
        None => format!("{seen}, with no output"),
    })
}

// Why a run's suite, or the install before it, couldn't run, when it couldn't: a runtime missing, a signal, or an
// exit the project calls its infrastructure's, which is no defect of the code (decision 14).
pub(super) fn infra(project: &str, run: &FinalRun, ctx: Ctx<'_>) -> Option<String> {
    let listed = listed(project, ctx);
    let (what, exit, output) = match &run.install {
        Some(i) => ("install", i.exit, i.output.as_str()),
        None if run.ran => ("suite", run.exit, run.output.as_str()),
        None => return None,
    };
    match exit {
        Some(0) => None,
        Some(126 | 127) | None => {
            let exit = exit.map_or("a signal ended it".to_owned(), |e| format!("exit {e}"));
            Some(format!("the {what} couldn't run ({exit}): {}", tail(output)))
        }
        Some(code) if u8::try_from(code).is_ok_and(|e| listed.contains(&e)) => {
            Some(format!("the {what}'s infrastructure failed (exit {code}): {}", tail(output)))
        }
        Some(_) => None,
    }
}

/// What makes a run's clone not the candidate's alone.
pub(super) enum Fault {
    /// It wasn't as the run started, in words.
    Before(String),
    /// The run moved its commit or changed what it holds, in words.
    Changed(String),
}

impl Fault {
    pub(super) fn words(self) -> String {
        let (Self::Before(words) | Self::Changed(words)) = self;
        words
    }
}

// The commit and the tracked files were the candidate's before the run, and still are after.
pub(super) fn unchanged(run: &FinalRun, head: &Sha, tree: &str) -> Result<(), Fault> {
    let (b, a) = (&run.before, &run.after);
    let at = |h: &Option<Sha>| h.as_ref().map_or("no commit".to_owned(), |x| x.short().to_owned());
    if b.head.as_ref() != Some(head) {
        let words = format!("its clone was at {} as it started, not at {}", at(&b.head), head.short());
        return Err(Fault::Before(words));
    }
    if !b.clean || b.tree.as_deref() != Some(tree) {
        return Err(Fault::Before("its clone had changes not committed as it started".to_owned()));
    }
    if a.head != b.head {
        return Err(Fault::Changed(format!("its clone's commit moved to {} while it ran", at(&a.head))));
    }
    if !a.tracked_clean || a.tree != b.tree {
        let paths = if a.changed.is_empty() { String::new() } else { format!(": {}", a.changed.join(", ")) };
        return Err(Fault::Changed(format!("tracked files of its clone changed while it ran{paths}")));
    }
    Ok(())
}
