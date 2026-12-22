//! A review run's result (fac-269): reported to the operator, a colleague's PR result posted as its comments, ours only clean
//! (fac-375), and the card closed once posting settles. A review verdict alone never merges a PR.

use mork_types::CardId;
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::card::{Card, Stage};
use mork_types::work::Failing;

use crate::decide::Ctx;
use crate::post::Poster;

/// A clean automatic review's one comment on the whole PR, and a verified PR of ours' (fac-375).
pub const NO_FINDINGS: &str = "No findings.";

// The start of a failed suite's one comment on the whole PR, its failing tests listed under it.
const TESTS_FAILED: &str = "Tests failed";

// The one comment on the whole PR when a candidate's install failed before checks or before the suite.
const INSTALL_FAILED: &str = "Install failed";

// What a clean PR comment adds when its suite passed walled alone (fac-847).
const WALLED_ONLY_COMMENT: &str = "Walled suite passed; host wall tests were skipped for outside PR verification.";

/// What a completed run's suite or install gives its result: why the run can't pass, the failing tests it named,
/// whether it passed walled alone (fac-847), whether an install failed, and whether it stopped before checks (fac-998).
#[derive(Debug, Default)]
pub struct SuiteOutcome<'a> {
    pub unmet: Option<String>,
    pub failing: &'a [Failing],
    pub walled_only: bool,
    pub install_failed: bool,
    pub stopped_before_checks: bool,
}

impl SuiteOutcome<'_> {
    fn skipped_walls(&self) -> bool {
        self.walled_only && self.unmet.is_none()
    }
}

/// Reports the completed run, posts every PR result, and closes once posting finishes.
pub fn report(p: &mut Poster<'_>, card: Card, clean: bool, suite: SuiteOutcome<'_>, ctx: Ctx<'_>) {
    let text = match card.pr {
        Some(pr) => posted(p, &card, pr, clean, &suite, ctx),
        None => Some(branch(&card, clean, &suite)),
    };
    if let Some(text) = text {
        let skipped = if suite.skipped_walls() {
            " The suite's walled phase alone ran and passed: its host wall tests were skipped for this outside review."
        } else {
            ""
        };
        super::cards::to_operator(p, &card.id, &format!("{text}{skipped}"));
    }
    done_once_posted(p, &card.id, ctx);
}

fn post_comment(p: &mut Poster<'_>, card: &Card, pr: u64, body: String, ctx: Ctx<'_>) {
    let (id, repo) = (card.id.clone(), crate::queue::pr::repo_of(card, ctx.config));
    let what = ActionWhat::Comment { source: None, card: id, pr, file: String::new(), line: 0, body, repo };
    // Each finished run's result is its own, as a run finishes once: a retry is its same action.
    super::findings::comment(p, what, true);
}

fn failed_comment(head: &str, suite: &SuiteOutcome<'_>) -> String {
    let label = if suite.install_failed { INSTALL_FAILED } else { TESTS_FAILED };
    if suite.failing.is_empty() || suite.install_failed {
        return format!("{label}{head}.");
    }
    format!("{label}{head}.\n\n```\n{}\n```", crate::queue::failing::listed(suite.failing))
}

fn stopped_text(pr: u64, unmet: Option<&str>) -> String {
    let reason = unmet.unwrap_or("its install failed");
    let lead = reason.strip_prefix("its ").map_or_else(
        || format!("Verification stopped before checks ({reason})"),
        |rest| format!("Its {rest} before checks"),
    );
    format!("{lead}: PR {pr} gets one comment saying its install failed.")
}

fn pr_notice(pr: u64, has_findings: bool, unmet: Option<&str>, findings: &str, install_failed: bool) -> String {
    let saying = if install_failed { "its install failed" } else { "its tests failed" };
    match (has_findings, unmet) {
        (true, None) => format!("The review has findings: {findings}."),
        (true, Some(why)) => format!("The review has findings, and {why}: {findings}, beside one saying {saying}."),
        (false, Some(why)) => {
            format!("The review has no findings, but {why}: PR {pr} gets its result and one comment saying {saying}.")
        }
        (false, None) => format!("The review has no findings: PR {pr} gets one comment saying so."),
    }
}

// Each completed PR run's findings or clean result posted, and any suite or install failure.
fn posted(
    p: &mut Poster<'_>,
    card: &Card,
    pr: u64,
    clean: bool,
    suite: &SuiteOutcome<'_>,
    ctx: Ctx<'_>,
) -> Option<String> {
    let unmet = suite.unmet.as_deref();
    let has_findings =
        !card.findings.is_empty() || card.review.as_ref().is_some_and(|r| r.open_findings().next().is_some());
    if crate::queue::approval::owner(p.state, card.project.as_str(), pr).is_some() {
        return ours(p, card, pr, !clean || has_findings || unmet.is_some(), ctx);
    }
    let head = card.head.as_ref().map_or_else(String::new, |h| format!(" at {}", h.short()));
    if suite.stopped_before_checks {
        post_comment(p, card, pr, format!("{INSTALL_FAILED}{head}."), ctx);
        return Some(stopped_text(pr, unmet));
    }
    let findings = if has_findings { super::findings::failed(p, card, ctx) } else { String::new() };
    let result = (!has_findings).then(|| match suite.skipped_walls() {
        true => format!("{NO_FINDINGS}\n\n{WALLED_ONLY_COMMENT}"),
        false => NO_FINDINGS.to_owned(),
    });
    let failed = unmet.map(|_| failed_comment(&head, suite));
    for body in result.into_iter().chain(failed) {
        post_comment(p, card, pr, body, ctx);
    }
    if clean && unmet.is_none() {
        crate::queue::approval::notify_reviewed(p, card, ctx);
    }
    let text = pr_notice(pr, has_findings, unmet, &findings, suite.install_failed);
    if suite.install_failed {
        return Some(text);
    }
    let forge = ctx.config.forge_label(&card.project);
    if !ctx.config.projects.get(&card.project).is_some_and(|p| p.forge.merges_on_approval()) {
        return Some(format!("{text} Merge the PR manually on {forge}."));
    }
    Some(format!("{text} Only your approval on {forge} merges it, once its run passed on the head you approved."))
}

// A review of our own PR, an older build's or of a head no verification passed: its findings and its failed suite go
// to our card's foreman alone, the operator told nothing; the PR gets only a clean result (fac-375).
fn ours(p: &mut Poster<'_>, card: &Card, pr: u64, failed: bool, ctx: Ctx<'_>) -> Option<String> {
    if failed {
        return None;
    }
    let (id, repo) = (card.id.clone(), crate::queue::pr::repo_of(card, ctx.config));
    let what = ActionWhat::Comment {
        source: None,
        card: id,
        pr,
        file: String::new(),
        line: 0,
        body: NO_FINDINGS.to_owned(),
        repo,
    };
    super::findings::comment(p, what, true);
    crate::queue::approval::notify_reviewed(p, card, ctx);
    Some(format!("The review of our PR {pr} has no findings: it gets one comment saying so."))
}

// A branch's result: its findings, or clean, and why it can't land if so.
fn branch(card: &Card, clean: bool, suite: &SuiteOutcome<'_>) -> String {
    let name = card.branch.as_deref().unwrap_or_default();
    let (n, listed) = (card.findings.len(), crate::lifecycle::fixes::listed(&card.findings));
    let unmet = suite.unmet.as_deref();
    if suite.stopped_before_checks {
        let why = unmet.unwrap_or("its install failed");
        return format!("The run of branch {name} failed before checks: {why}.");
    }
    if clean {
        return match unmet {
            None => "The review is clean: nothing to comment.".to_owned(),
            Some(why) => format!("The review is clean, but {why}."),
        };
    }
    match unmet.filter(|_| suite.install_failed) {
        Some(why) => format!("The review of branch {name} failed, with {n} finding(s), and {why}:\n\n{listed}"),
        None => format!("The review of branch {name} failed, with {n} finding(s):\n\n{listed}"),
    }
}

/// Closes a completed entry once its result comments finish, retaining its seats and review history.
pub fn done_once_posted(p: &mut Poster<'_>, id: &CardId, ctx: Ctx<'_>) {
    let Some(c) = p.card(id).filter(|c| c.stage == Stage::Review && c.landing.is_none()) else { return };
    let current = c.review.as_ref().filter(|r| r.reword.is_empty()).and_then(|r| r.finished.as_ref());
    if !super::gate::entry(&c) || !current.is_some_and(|f| c.head.as_ref() == Some(&f.head)) {
        return;
    }
    let mine = own(p, id);
    if mine.iter().any(|a| !matches!(a.status, ActionStatus::Done | ActionStatus::Dropped)) {
        return;
    }
    let project = c.project.clone();
    // Our PR's ending is no news of the operator's: its results went to our card's foreman (fac-375).
    if !c.pr.is_some_and(|n| crate::queue::approval::owner(p.state, c.project.as_str(), n).is_some()) {
        let threads = super::threads::notice(p, &c);
        super::cards::to_operator(p, id, &format!("The review card is complete.{threads}"));
    }
    crate::lifecycle::stops::superseded(p, c, ctx);
    crate::agents::closing::card_ended(p, id, false, ctx.config);
    crate::queue::train::maintain(p, project.as_str(), ctx);
}

/// A review card's comments of its run, as unrelated approval comments must not close a review whose result
/// is still being posted.
pub(super) fn own(p: &Poster<'_>, id: &CardId) -> Vec<Action> {
    let review = p.card(id).and_then(|c| c.review);
    let mine = |a: &Action| review.as_ref().is_none_or(|r| r.comments.contains(&a.id));
    let of = |a: &Action| matches!(&a.what, ActionWhat::Comment { card, .. } | ActionWhat::ReplyComment { card, .. } if card == id);
    p.all_actions().filter(|a| of(a) && mine(a)).cloned().collect()
}
