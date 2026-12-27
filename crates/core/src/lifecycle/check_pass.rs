//! When a recorded pass of the checks still counts: on its own commit, with the command, the checks folder's commit or the
//! container's image that a run would have now.

use mork_types::Sha;
use mork_types::card::Card;
use mork_types::checks::{CheckPass, ChecksBy};
use mork_types::config::Config;
use mork_types::work::CheckRun;

use super::gates::has_checks;
use crate::container::{clones, runs};
use crate::decide::Ctx;
use crate::post::Poster;
use crate::state::State;

// What the checks would run with now; none while the folder's commit or the container's image isn't known.
fn now(state: &State, card: &Card, config: &Config) -> Option<ChecksBy> {
    let checks = config.projects.get(&card.project)?.active_checks()?;
    let mut by = checks.by();
    if clones::owns(card) {
        by.image = Some(runs::image(state, card)?.to_owned());
    } else if !checks.is_plain() {
        by.folder_commit = Some(state.world.checks_folders.get(&card.project)?.clone());
    }
    Some(by)
}

/// Whether `commit` needs no run of the checks: the project has none, or `pass` is one that a run now would repeat.
pub(crate) fn stands(p: &Poster<'_>, card: &Card, pass: Option<&CheckPass>, commit: &Sha, ctx: Ctx<'_>) -> bool {
    !has_checks(card, ctx)
        || pass.is_some_and(|x| x.commit == *commit && now(p.state, card, ctx.config).as_ref() == Some(&x.by))
}

/// Whether the submitted head needs no run of the checks.
pub fn head_stands(p: &Poster<'_>, card: &Card, ctx: Ctx<'_>) -> bool {
    card.head.as_ref().is_some_and(|head| stands(p, card, card.gates.pass.as_ref(), head, ctx))
}

/// The pass that a run which found nothing earns against `base`; none for a run an older build launched.
pub(crate) fn earned(run: &CheckRun, base: &Sha) -> Option<CheckPass> {
    run.by.clone().map(|by| CheckPass { commit: run.head.clone(), base: base.clone(), by })
}
