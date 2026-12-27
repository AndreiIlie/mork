//! The install, checks and suite that Mork runs in a card's builder's container, or in its verification container: which
//! settings its checks can run under, what a result is tied to, and what makes it count for nothing.

use std::path::{Component, Path, PathBuf};

use mork_types::Sha;
use mork_types::card::Card;
use mork_types::config::{Config, ProjectConfig};
use mork_types::container::Phase;
use mork_types::work::{CheckRun, Checkout, FinalRun, Purpose};
use serde_json::json;

use super::clones::{builder, owns};
use super::{of_seat, verify};
use crate::lifecycle::gates::Found;
use crate::post::Poster;
use crate::state::State;

/// The path with no `.` or `..` left, read as text: whether a link leads elsewhere, only the host knows.
pub fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c),
        }
    }
    out
}

// Whether the command holds the path itself, not one that only begins or ends as it does.
fn names(command: &str, path: &Path) -> bool {
    let path = path.display().to_string();
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'));
    !path.is_empty()
        && command.match_indices(&path).any(|(at, _)| {
            let (before, after) = (&command[..at], &command[at + path.len()..]);
            !part(before.chars().next_back()) && !part(after.chars().next())
        })
}

/// Why the project's checks can't run in its containers, by the paths as its settings write them.
pub fn unfit(project: &ProjectConfig) -> Option<String> {
    let k = project.active_checks()?;
    let repo = plain(Path::new(&project.repo));
    let Some(set) = k.folder() else {
        return names(k.command(), &repo).then(|| {
            format!(
                "`checks` names {}, and no container has that folder. Have the command name paths inside the clone, where \
                 it runs",
                repo.display()
            )
        });
    };
    let folder = plain(Path::new(set));
    let fault = if !folder.starts_with(&repo) {
        format!("`checks.folder` is {set}, outside the project's checkout {}", project.repo)
    } else {
        let named = [&folder, &repo].into_iter().find(|path| names(k.command(), path))?;
        format!("`checks.command` names {}", named.display())
    };
    Some(format!(
        "{fault}, and no container has that folder. Move the checks into the project or its image, and set \
         `checks.folder` to the project's checkout"
    ))
}

/// Why the work's checks can't run in the card's containers, as the settings are now.
pub(super) fn refused(config: &Config, card: &Card, w: &Purpose) -> Option<String> {
    let checks = matches!(w, Purpose::Check { .. } | Purpose::TrainRun { checks: true, .. });
    config.projects.get(&card.project).filter(|_| checks).and_then(unfit)
}

/// The ID of the image whose container the card's runs are made in; none for a card on the host, or for a container that
/// Docker lost, since the next one may be made from another image.
pub(crate) fn image<'s>(state: &'s State, card: &'s Card) -> Option<&'s str> {
    if verify::serves(card) {
        return verify::image(state, card);
    }
    let a = state.agents.get(&builder(&card.id)).filter(|_| owns(card))?;
    of_seat(state, a).filter(|c| c.phase != Phase::Gone)?.image_id.as_deref()
}

/// What a container's run of the checks is credited to, beside its commit.
pub fn supplied(image: &str, command: &str) -> String {
    format!("{image} {command}")
}

/// Why a run on `head` counts for nothing, by the builder's clone before and after it.
pub fn void(before: &Checkout, after: &Checkout, head: &Sha) -> Option<String> {
    let differs = |c: &Checkout, when: &str| {
        if c.head.as_ref() != Some(head) {
            let at = c.head.as_ref().map_or("no commit", Sha::as_str);
            return Some(format!("your clone was at {at} {when} it, not at {head}"));
        }
        (!c.clean).then(|| format!("these paths weren't clean {when} it: {}", c.dirty.join(", ")))
    };
    differs(before, "before").or_else(|| differs(after, "after"))
}

/// The request that a void run sends its builder.
pub(crate) fn void_words(what: &str, why: &str, tied: Option<String>) -> String {
    let tied = tied.map(|t| format!("\n\nIt ran in {BUILDERS}: {t}.")).unwrap_or_default();
    format!(
        "Mork ran {what} in your clone, and the result counts for nothing: {why}. A script of yours may still be \
         writing there: stop it. Then commit or remove what is left, have Git ignore what your tools write, and end \
         `built` again.{tied}"
    )
}

/// What a run's result is tied to, in words.
pub(crate) fn tied(commit: &str, image: &str, command: &str) -> String {
    format!("commit {commit}, image {image}, command `{command}`")
}

/// The same for a container card's checks; none for a host's, whose folder supplied them.
pub(crate) fn checks_tied(card: &Card, run: &CheckRun) -> Option<String> {
    let (image, command) = run.folder_commit.split_once(' ').filter(|_| owns(card))?;
    Some(tied(run.head.as_str(), image, command))
}

/// The same for a suite on the commit that `run` was made on.
pub(crate) fn suite_tied(run: &FinalRun, test: &str) -> Option<String> {
    run.image.as_ref().map(|image| tied(run.head.as_str(), image, test))
}

/// The same for the last command that a candidate's run in a container came to.
pub(crate) fn run_tied(purpose: &Purpose, run: &FinalRun) -> Option<String> {
    let test = if let Purpose::TrainRun { test, .. } = purpose { test.as_deref() } else { None };
    let checks = || run.checks.as_ref().and_then(|c| c.folder_commit.split_once(' ')).map(|(_, command)| command);
    let last = match &run.install {
        Some(install) => install.command.as_deref(),
        None => test.filter(|_| run.ran).or_else(checks),
    };
    suite_tied(run, last?)
}

const BUILDERS: &str = "the builder's container";

/// The container that a container card's runs are made in, in words.
pub(crate) fn place(card: &Card) -> &'static str {
    if verify::serves(card) { "its verification container" } else { BUILDERS }
}

/// A sentence that says where a run was made, between `lead` and `end`; nothing for a run on the host.
pub(crate) fn ran_there(card: &Card, lead: &str, tied: Option<String>, end: &str) -> String {
    tied.map(|t| format!("{lead} ran in {}: {t}{end}", place(card))).unwrap_or_default()
}

/// Adds a container run's image ID and command to its journal payload when both are known.
pub(crate) fn tie_data(data: &mut serde_json::Value, run: &FinalRun, cmd: Option<&str>) {
    if let (Some(image), Some(cmd)) = (&run.image, cmd) {
        (data["image"], data["command"]) = (image.as_str().into(), cmd.into());
    }
}

/// Records a container's suite whose end is no verdict on the commit: `untrusted`, or `void`.
pub(crate) fn suite_uncounted(p: &mut Poster<'_>, card: &Card, purpose: &Purpose, run: &FinalRun, result: &str) {
    if let (Purpose::TrainRun { test: Some(test), .. }, Some(image), true) = (purpose, &run.image, run.ran) {
        let data = json!({"head": card.head, "commit": run.head, "image": image, "command": test, "result": result});
        p.journal("suite.uncounted", Some(card.id.as_str()), data);
    }
}

/// Records what a container card's checks ended as, and says in its room that they passed. `discarded` says that the
/// whole run counts for nothing.
pub(crate) fn checked(
    p: &mut Poster<'_>,
    card: &Card,
    run: &CheckRun,
    verdict: &Result<Found, String>,
    discarded: bool,
) {
    let Some(tied) = checks_tied(card, run) else { return };
    let (image, command) = run.folder_commit.split_once(' ').unwrap_or_default();
    let (result, findings) = match verdict {
        _ if discarded || run.void.is_some() => ("void", 0),
        Ok(Found::Passed) => ("passed", 0),
        Ok(Found::Findings(n)) => ("findings", *n),
        Ok(Found::Failed(_)) => ("failed", 0),
        Err(_) => ("untrusted", 0),
    };
    let data = json!({"head": run.head, "image": image, "command": command, "result": result, "findings": findings});
    p.journal("checks.result", Some(card.id.as_str()), data);
    if result == "passed" {
        let text = format!("The checks passed in {}: {tied}.", place(card));
        crate::queue::members::say(p, &card.id, "checks passed", &text);
    }
}
