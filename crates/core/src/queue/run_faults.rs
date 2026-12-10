// What makes a candidate's run no verdict on its code (decision 14): a checkout that changed around it, or a
// suite or an install that couldn't run.

use mork_types::Sha;
use mork_types::work::FinalRun;

use crate::decide::Ctx;

// The suite's last lines, joined, for a red ask.
fn tail(output: &str) -> String {
    let last: Vec<&str> = output.lines().rev().take(5).collect();
    last.into_iter().rev().collect::<Vec<_>>().join(" / ")
}

// Why a run's suite, or the install before it, couldn't run, when it couldn't: a runtime missing, a signal, or an
// exit the project calls its infrastructure's, which is no defect of the code (decision 14).
pub(super) fn infra(project: &str, run: &FinalRun, ctx: Ctx<'_>) -> Option<String> {
    let listed = ctx.config.projects.get(project).map(|x| x.infra_exits.as_slice()).unwrap_or_default();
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

// The commit and the tracked files were the candidate's before the run, and still are after.
pub(super) fn unchanged(run: &FinalRun, head: &Sha, tree: &str) -> Result<(), String> {
    let (b, a) = (&run.before, &run.after);
    let at = |h: &Option<Sha>| h.as_ref().map_or("no commit".to_owned(), |x| x.short().to_owned());
    if b.head.as_ref() != Some(head) {
        return Err(format!("its clone was at {} as it started, not at {}", at(&b.head), head.short()));
    }
    if !b.clean || b.tree.as_deref() != Some(tree) {
        return Err("its clone had changes not committed as it started".to_owned());
    }
    if a.head != b.head {
        return Err(format!("its clone's commit moved to {} while it ran", at(&a.head)));
    }
    if !a.tracked_clean || a.tree != b.tree {
        return Err("tracked files of its clone changed while it ran".to_owned());
    }
    Ok(())
}
