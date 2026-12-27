//! Eligible open PRs into the base or with a matching review tag are verified on first sight, a new head or a new destination.
//! GitHub fork PRs and our own already verified heads are excluded (fac-375).

use mork_types::action::ActionStatus;
use mork_types::ask::AskKind;
use mork_types::card::{Card, Mode};
use mork_types::config::ProjectConfig;
use mork_types::review::{HeadChange, Review};
use mork_types::work::OpenPr;
use mork_types::{ActionId, CardId};
use serde_json::Value;

use crate::decide::{Ctx, Decision, Intent};
use crate::messages::asks;
use crate::post::Poster;
use crate::state::{Change, State};

/// Whether the card's project publishes pull requests.
pub fn prs(c: &Card, ctx: Ctx<'_>) -> bool {
    ctx.config.projects.get(&c.project).is_some_and(|p| p.forge.hosted())
}

/// Whether the destination alone qualifies an eligible PR for automatic review.
pub fn watched(p: &ProjectConfig, dest: &str) -> bool {
    p.forge.hosted() && dest == p.base
}

// Whether a PR is reviewed automatically: base PRs, and tagged requests into any branch when configured.
fn reviews_itself(project: &str, pr: &OpenPr, ctx: Ctx<'_>) -> bool {
    ctx.config.projects.get(project).is_some_and(|p| watched(p, &pr.dest) || pr.review_requested)
}

/// The poller read a project's open PRs: those the rules review start by themselves (fac-98); no ask
/// is raised for the rest, and a `new-pr` ask of the project still open from before is closed (fac-273).
pub fn open_prs(state: &State, project: &str, prs: &[OpenPr], ctx: Ctx<'_>) -> Decision {
    let mut p = Poster::for_ctx(state, ctx);
    let prefix = format!("(review {project} ");
    let obsolete: Vec<mork_types::AskId> = p
        .all_asks()
        .filter(|a| a.open && a.kind == AskKind::NewPr && a.text.contains(&prefix))
        .map(|a| a.id.clone())
        .collect();
    for a in obsolete {
        asks::close_one(&mut p, &a);
    }
    review_open(&mut p, project, prs, ctx);
    left(&mut p, project, prs);
    p.other.push(Change::SetOpenPrs { project: project.into(), prs: prs.to_vec() });
    let mut d = Decision::default();
    p.finish(&mut d);
    d
}

// A PR review card whose PR left the open list: live ones (unless `review.merge` already polls them) and ended ones
// still holding kept seat containers are read so merge or closure ends them or drops their containers (fac-161).
fn left(p: &mut Poster<'_>, project: &str, prs: &[OpenPr]) {
    let asked = |c: &Card| c.review.as_ref().is_some_and(|r| r.merge);
    let kept = |c: &Card| {
        super::end::pr_card(c)
            && !c.stage.is_live()
            && c.review.as_ref().is_some_and(|r| !r.pr_closed)
            && crate::container::has_kept(p.state, &c.id)
    };
    let gone: Vec<CardId> = p
        .state
        .cards
        .values()
        .filter(|c| c.project == project && ((super::end::ends_with_pr(c) && !asked(c)) || kept(c)))
        .filter(|c| !prs.iter().any(|x| c.pr == Some(x.pr)))
        .map(|c| c.id.clone())
        .collect();
    for card in gone {
        p.intent(Intent::ReadPr { card });
    }
}

// Enters detected PRs into the train on first sight or head movement, reusing their review cards.
// Persisted card heads prevent duplicate runs after restart (fac-98, fac-111).
fn review_open(p: &mut Poster<'_>, project: &str, prs: &[OpenPr], ctx: Ctx<'_>) {
    let tagged_project = ctx.config.projects.get(project).is_some_and(|c| c.forge.has_review_trigger());
    let mut fetch = None;
    for pr in prs.iter().filter(|pr| !pr.fork) {
        crate::queue::approval::close_stale(p, project, pr);
        if ours(p, project, pr, ctx) {
            continue;
        }
        let card = p.card(&super::cards::card_id(project, pr.pr));
        let auto = crate::container::verify::startable(project, ctx).is_ok()
            && (reviews_itself(project, pr, ctx) || published(p, project, pr));
        match card {
            Some(c) if c.stage.is_live() => {
                let follows = !tagged_project || auto || c.review.as_ref().is_some_and(|r| !r.auto);
                update_live(p, c, pr, (follows, &mut fetch), ctx);
            }
            Some(c) if !auto || (crate::queue::entries::has(&c, &pr.head) && same_dest(&c, pr, ctx)) => {}
            None if !auto => {}
            _ => {
                let dest = Some(pr.dest.clone())
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| crate::queue::approval::MASTER.to_owned());
                let review = Review { auto: true, dest: Some(dest), ..Review::default() };
                let _ = super::cards::start(p, project, pr, review, None, ctx);
                fetch.get_or_insert_with(|| p.fetch(project));
            }
        }
    }
}

// Whether the PR still goes where its review card has it going; a read naming no destination changes none.
fn same_dest(c: &Card, pr: &OpenPr, ctx: Ctx<'_>) -> bool {
    let base = ctx.config.projects.get(&c.project).map(|x| x.base.as_str()).unwrap_or_default();
    let kept = c.review.as_ref().and_then(|r| r.dest.as_deref()).unwrap_or(base);
    pr.dest.is_empty() || kept == pr.dest
}

fn update_live(
    p: &mut Poster<'_>,
    mut c: Card,
    pr: &OpenPr,
    (follows, fetch): (bool, &mut Option<ActionId>),
    ctx: Ctx<'_>,
) {
    use crate::queue::entries;

    let moved = follows && entries::moves(&c, &pr.head);
    let synced = follows && entries::sync_open_head(&mut c, &pr.head);
    let current = follows && !c.paused && entries::has(&c, &pr.head);
    let retargeted = follows && !moved && !c.paused && crate::reviews::gate::entry(&c) && !same_dest(&c, pr, ctx);
    let base = ctx.config.projects.get(&c.project).map(|x| x.base.as_str()).unwrap_or_default();
    let Some(r) = c.review.as_deref_mut() else { return };
    let context_changed = r.tickets != pr.tickets || r.description != pr.description;
    super::cards::copy_context(r, pr);
    if moved {
        let dest = r.dest.as_deref().unwrap_or(base);
        if dest == pr.dest
            && let Some(round) = r.pending()
            && let Some(old_head) = &c.head
        {
            if r.head_change.as_ref().is_none_or(|change| needs_fetch(p, pr, change)) {
                let fetch = fetch.get_or_insert_with(|| p.fetch(c.project.as_str())).clone();
                r.head_change = Some(HeadChange {
                    fetch,
                    head: pr.head.clone(),
                    old_head: old_head.clone(),
                    dest: pr.dest.clone(),
                    base: round.base.clone(),
                    round: round.n,
                    candidate: round.commit.clone(),
                });
                p.put_card(c);
            } else if context_changed {
                p.put_card(c);
            }
            return;
        }
        r.dest = Some(pr.dest.clone()).filter(|d| !d.is_empty());
        r.head_change = None;
        fetch.get_or_insert_with(|| p.fetch(c.project.as_str()));
        return entries::moved(p, c, &pr.head);
    }
    if retargeted {
        r.dest = Some(pr.dest.clone());
        r.head_change = None;
        fetch.get_or_insert_with(|| p.fetch(c.project.as_str()));
        return entries::retargeted(p, c, &pr.head, &pr.dest);
    }
    let cancelled = (current || !follows && !c.paused) && r.head_change.take().is_some();
    if cancelled {
        super::verdict::head_ready(p, c, ctx);
    } else if synced || context_changed {
        p.put_card(c);
    }
}

fn needs_fetch(p: &Poster<'_>, pr: &OpenPr, change: &HeadChange) -> bool {
    change.head != pr.head
        || p.action(change.fetch.as_str())
            .is_none_or(|a| a.cancelled || matches!(a.status, ActionStatus::Done | ActionStatus::Dropped))
}

/// Settles only comparisons that still describe the latest observed change and run.
pub(crate) fn fetched(p: &mut Poster<'_>, project: &str, result: &Value, ctx: Ctx<'_>) {
    let Ok(changes) = serde_json::from_value::<std::collections::BTreeMap<CardId, (HeadChange, bool)>>(
        result["review_heads"].clone(),
    ) else {
        return;
    };
    for (id, (change, same)) in changes {
        let Some(mut c) = p.card(&id).filter(|c| c.project == project && c.stage.is_live() && !c.paused) else {
            continue;
        };
        if c.review.as_ref().and_then(|r| r.head_change.as_ref()) != Some(&change) {
            continue;
        }
        if same && bind_head(&mut c, &change) {
            super::verdict::head_ready(p, c, ctx);
        } else {
            crate::queue::entries::moved(p, c, &change.head);
        }
    }
}

fn bind_head(c: &mut Card, change: &HeadChange) -> bool {
    let Some(r) = c.review.as_deref_mut() else { return false };
    let Some(round) = r.pending_mut().filter(|round| {
        round.n == change.round
            && round.commit == change.candidate
            && round.base == change.base
            && round.head.as_ref() == Some(&change.old_head)
    }) else {
        return false;
    };
    c.head = Some(change.head.clone());
    round.head = c.head.clone();
    r.head_change = None;
    true
}

// Whether a PR is our live card's publication at a head its verification passed on the base it merges into (fac-375):
// no second review of it starts. Its PR by number, or before the number is known, by its branch; any other is reviewed.
fn ours(p: &Poster<'_>, project: &str, pr: &OpenPr, ctx: Ctx<'_>) -> bool {
    let Some(base) = ctx.config.projects.get(project).map(|c| c.base.as_str()) else { return false };
    let mine = |c: &Card| c.project == project && c.mode != Mode::Review && c.stage.is_live();
    let published = |c: &Card| match c.pr {
        Some(n) => n == pr.pr,
        None => c.branch.clone().unwrap_or_else(|| c.id.as_str().to_owned()) == pr.branch,
    };
    pr.dest == base && p.card_where(|c| mine(c) && published(c) && c.verified_pushes.contains(&pr.head)).is_some()
}

// Whether a PR is our live card's, published by an older build: its own entry reviews it (fac-111).
fn published(p: &Poster<'_>, project: &str, pr: &OpenPr) -> bool {
    crate::queue::approval::owner(p.state, project, pr.pr).is_some()
}
