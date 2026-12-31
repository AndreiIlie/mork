//! Heads and their gates (4.2.3, 4.6, 4.7, 4.10): a head taken after the builder's turn, the checks on it, and
//! the card ready, its verification starting once they pass (fac-652); a deliverable another follows rolls over.

use mork_types::Sha;
use mork_types::action::ActionWhat;
use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, Mode, Stage};
use mork_types::reply::Role;
use mork_types::work::{CheckRun, CloneStatus, Purpose, Taken};
use mork_types::{CardId, JobId};
use serde_json::Value;

use crate::container::runs;
use crate::decide::Ctx;
use crate::messages::asks::{self, Raise};
use crate::messages::requests::{ask_agent, primary, tell_agent};
use crate::post::Poster;

pub fn has_checks(card: &Card, ctx: Ctx<'_>) -> bool {
    ctx.config.projects.get(&card.project).is_some_and(|p| p.active_checks().is_some())
}

/// Accepts the latest bundle, taking a new head or refreshing its ancestry before submission.
/// A `built` with no committed change asks for a commit.
pub fn bundle_ended(p: &mut Poster<'_>, mut card: Card, job: &JobId, s: CloneStatus, ctx: Ctx<'_>) {
    // A bundle the run asked for or recorded since reads its clone later: its end takes the head,
    // and answers the `built` (fac-97). One of a withdrawn submission takes none (fac-591).
    let later = card.bundled.as_ref().and_then(|b| b.job.as_ref()).is_some_and(|j| j != job);
    if bundle_owed(p, &card.id) || later || card.retired.contains(job) {
        p.journal("bundle.superseded", Some(card.id.as_str()), serde_json::json!({"job": job, "head": s.head}));
        return;
    }
    let read = s.head.clone().filter(|_| s.bundle);
    if let Some(b) = card.bundled.as_mut().filter(|b| b.job.as_ref() == Some(job)) {
        b.head.clone_from(&read);
    }
    card.gates.clean = s.clean;
    let moved = read.as_ref().is_some_and(|h| card.head.as_ref() != Some(h));
    let submit = card.gates.built_pending && card.gates.clean && !late_head(&card);
    let id = card.id.clone();
    p.put_card(card.clone());
    // A closed or landed card's last bundle: its head taken if new, then its clone removed (R8, fac-171).
    if ended(&card) && !moved {
        p.act(ActionWhat::RemoveClone { card: id, run: card.run, keep_proofs: false });
        return;
    }
    if let Some(head) = read.filter(|_| moved || submit) {
        p.act_as(ActionWhat::Take { card: id, head, job: job.clone() }, true);
        return;
    }
    if card.gates.built_pending {
        built(p, card, false, None, ctx);
    }
}

fn late_head(card: &Card) -> bool {
    matches!(card.stage, Stage::Ready | Stage::Merging | Stage::Done)
}

// A dirty tree gets a request to commit, which costs no round; the head past its gates stays where it
// is (fac-97). A deliverable another follows rolls over at its clean head instead of submitting the card.
fn built(p: &mut Poster<'_>, mut card: Card, moved: bool, take: Option<&Taken>, ctx: Ctx<'_>) {
    card.gates.built_pending = false;
    let rollover = card.gates.rollover.take();
    crate::reviews::triage::withdraw(p, &mut card);
    let id = card.id.clone();
    if !card.gates.clean {
        p.put_card(card);
        let text = "Your `built` left uncommitted changes. Commit what belongs to the change, remove the rest, then answer `built` again.";
        ask_agent(p, &id, Role::Builder, "Commit your changes", text);
        return;
    }
    if card.head.is_none() || (take.is_none() && !late_head(&card)) {
        p.put_card(card);
        ask_agent(
            p,
            &id,
            Role::Builder,
            "Nothing committed",
            "Nothing is committed past the base yet. Commit your change, then answer `built`.",
        );
        return;
    }

    if let Some(location) = take.and_then(|t| t.conflict_marker.as_deref()) {
        return refused_conflict(p, card, location);
    }
    if !moved && late_head(&card) {
        crate::reviews::picks::submitted(p, &mut card, ctx);
        card.fix_difficulty = None;
        return late(p, card);
    }
    if let Some(hit) = take.and_then(|t| t.internals.as_deref()) {
        return refused_internals(p, card, hit);
    }
    if let Some(next) = rollover {
        return super::handoff::rollover(p, card, next, ctx);
    }
    if card.mode == Mode::Full
        && let Some(tip) = take.map(|t| &t.base_tip)
        && card.fork.as_ref() != Some(tip)
    {
        card.gates.checking = None;
        card.gates.slot_wait = None;
        let why = crate::queue::joins::BEFORE_CHECKS;
        return crate::queue::joins::through_foreman(p, card, why, tip.clone(), ctx);
    }
    card.join = None;
    finish_deliverable(p, &mut card);
    crate::reviews::picks::submitted(p, &mut card, ctx);
    // A failed round's fix rating covered the requests until this submission; later ones take the peak again.
    card.fix_difficulty = None;
    p.journal("build.submitted", Some(id.as_str()), serde_json::json!({"head": card.head}));
    start_checks(p, card, ctx);
}

// The last deliverable's work ends at the head its `built` submits; a later fix keeps that first head and pick.
fn finish_deliverable(p: &mut Poster<'_>, card: &mut Card) {
    let Some(head) = card.head.clone() else { return };
    let from = super::handoff::started_at(card);
    let id = card.id.clone();
    let Some(plan) = card.plan.as_mut() else { return };
    let i = plan.current;
    let Some(d) = plan.deliverables.get_mut(i) else { return };
    let name = d.name.clone();
    if let Some(a) = d.approved.as_mut().filter(|a| a.verified.is_none()) {
        a.verified = Some(head.clone());
        super::handoff::record_completed(p, &id, &name, &head, from.as_ref());
    }
}

// A late `built` of the same head: its stage, gates and train candidate stay, the builder told why.
fn late(p: &mut Poster<'_>, card: Card) {
    let id = card.id.clone();
    let head = card.head.as_ref().map(|h| h.short().to_owned()).unwrap_or_default();
    let pr = card.pr;
    let at = match card.stage {
        Stage::Merging => "verifying or in the merge queue",
        Stage::Done => "landed",
        Stage::Ready
        | Stage::Starting
        | Stage::Brief
        | Stage::Build
        | Stage::Checks
        | Stage::Review
        | Stage::Second
        | Stage::Report
        | Stage::Closed => "through its gates",
    };
    p.journal("built.late", Some(id.as_str()), serde_json::json!({"head": card.head, "stage": card.stage}));
    p.put_card(card);
    let rerun = if pr.is_some() {
        format!(" `mork ctl rereview {id}` runs its PR's failed run again on that head.")
    } else {
        String::new()
    };
    let text = format!(
        "Your `built` found the clone at {head}, the head already {at}: nothing changes, and what it is in goes on. A new commit goes through the gates again.{rerun}"
    );
    tell_agent(p, &id, Role::Builder, &format!("{head} is already {at}"), &text);
}

/// Accepts a take only if no bundle is owed and it belongs to the latest bundle (fac-97).
pub fn take_returned(p: &mut Poster<'_>, card: Card, head: &Sha, job: &JobId, t: Taken, ctx: Ctx<'_>) {
    if card.retired.contains(job) {
        return super::retired::take_returned(p, &card, head, job);
    }
    let fresh = !bundle_owed(p, &card.id) && card.bundled.as_ref().is_some_and(|b| last_bundle(b, job, head));
    if fresh {
        taken(p, card, t, ctx);
    } else {
        p.journal("take.superseded", Some(card.id.as_str()), serde_json::json!({"head": head, "job": job}));
    }
}

/// Whether a take is of the card's last bundle, the one whose head it keeps (fac-97).
pub(crate) fn last_bundle(b: &mork_types::card::Bundled, job: &JobId, head: &Sha) -> bool {
    b.job.as_ref() == Some(job) && b.head.as_ref() == Some(head)
}

// A bundle of the card asked for and not yet recorded, which reads its clone after every one
// recorded: its request is the latest submission's (fac-97).
fn bundle_owed(p: &Poster<'_>, id: &CardId) -> bool {
    let of = |w: &Purpose| matches!(w, Purpose::Bundle { card, refresh: None, .. } if card == id);
    let asked = p.other.iter().any(|c| matches!(c, crate::state::Change::PutOwedWork(w) if of(w)));
    asked || p.state.owed_work.values().any(of)
}

/// A job recorded: a bundle of a card's is its run's latest, whose end alone takes a head (fac-97).
pub fn bundle_recorded(state: &crate::state::State, job: &mork_types::state::Job, d: &mut crate::decide::Decision) {
    // A refresh reads no head (fac-333).
    let Some(Purpose::Bundle { card, refresh: None, .. }) = &job.purpose else { return };
    let Some(mut c) = state.cards.get(card).cloned() else { return };
    c.bundled = Some(mork_types::card::Bundled { job: Some(job.id.clone()), head: None });
    d.changes.push(crate::state::Change::PutCard(Box::new(c)));
}

/// Whether a card's run is over, closed or landed: a bundle of it only keeps its head, then its
/// clone goes.
pub fn ended(c: &Card) -> bool {
    matches!(c.stage, Stage::Closed | Stage::Done)
}

// A head taken (the `take` action's result).
fn taken(p: &mut Poster<'_>, mut card: Card, t: Taken, ctx: Ctx<'_>) {
    let id = card.id.clone();
    if ended(&card) {
        card.head = Some(t.head);
        let run = card.run;
        p.put_card(card);
        p.act(ActionWhat::RemoveClone { card: id, run, keep_proofs: false });
        return;
    }
    if t.rewrites_pushed {
        (card.gates.built_pending, card.gates.rollover) = (false, None);
        crate::reviews::triage::withdraw(p, &mut card);
        p.put_card(card);
        let text = format!(
            "Head {} rewrites commits already pushed, so it isn't taken. Add commits on top of the pushed ones instead.",
            t.head
        );
        let role = primary(p, &id);
        ask_agent(p, &id, role, "Add commits on top", &text);
        return;
    }
    let same_round = card.stage == Stage::Merging
        && crate::queue::order::candidate(&card).and_then(|k| k.commit.as_ref()) == Some(&t.head)
        && crate::reviews::end::keep_open_submitted(p, &card, &t.head);
    let moved = card.head.as_ref() != Some(&t.head) && !same_round;
    // Its code changed while merging: it leaves for its gates (fac-10, decision 10).
    if moved && card.stage == Stage::Merging && card.landing.is_some() {
        card = crate::queue::members::left_for_head(p, card, &t.head, ctx);
    }
    if moved {
        // The round under way reviews what it no longer lands (fac-95); any open triage is stale.
        crate::reviews::triage::withdraw(p, &mut card);
        crate::reviews::end::moved(p, &card, &t.head);
        card.gates = mork_types::card::Gates {
            built_pending: card.gates.built_pending,
            review_difficulty: card.gates.review_difficulty.take(),
            rollover: card.gates.rollover.take(),
            clean: card.gates.clean,
            ..Default::default()
        };
    }
    // A new head at `ready` goes through the gates again: what waited on the old one goes.
    if moved && card.stage == Stage::Ready {
        asks::close(p, id.as_str(), &[AskKind::ApprovePr]);
    }
    // The base tip stays the one the clone holds: the mirror's may never have reached it (fac-12).
    card.head = Some(t.head.clone());
    card.fork = Some(t.fork.clone());
    if card.join.as_ref().is_some_and(|j| j.tip == t.fork) {
        card.join = None;
    }
    card.changed = t.changed.clone();
    card.contents = t.contents.clone();
    card.lines = t.lines;
    p.put_card(card.clone());
    if moved {
        crate::sandbox::work::taken(p, &card);
        crate::container::clones::taken(p, &card);
    }
    super::overlaps::compare(p, &id, ctx);
    let card = p.card(&id).unwrap_or(card);
    if card.gates.built_pending || moved && matches!(card.stage, Stage::Checks | Stage::Ready) {
        gate_taken(p, card, moved, &t, ctx);
    }
}

fn gate_taken(p: &mut Poster<'_>, card: Card, moved: bool, t: &Taken, ctx: Ctx<'_>) {
    if card.gates.built_pending {
        built(p, card, moved, Some(t), ctx);
    } else if let Some(location) = &t.conflict_marker {
        refused_conflict(p, card, location);
    } else if let Some(hit) = &t.internals {
        refused_internals(p, card, hit);
    } else {
        start_checks(p, card, ctx);
    }
}

fn refused_conflict(p: &mut Poster<'_>, mut card: Card, location: &str) {
    card.gates.checking = None;
    card.gates.slot_wait = None;
    let words = format!(
        "Build submission refused: unresolved Git conflict marker at {location}. Resolve the conflict, commit the fix, then answer `built`."
    );
    super::fixes::send_back(p, card, &words);
}

fn refused_internals(p: &mut Poster<'_>, mut card: Card, hit: &str) {
    card.gates.checking = None;
    card.gates.slot_wait = None;
    let words = format!(
        "Build submission refused in the commit messages: {hit}. Remove the wording from the commit messages, then answer `built`."
    );
    super::fixes::send_back(p, card, &words);
}

/// Starts the checks a stop left out, on the newest head: once nothing runs, holds or waits for them, and no capture
/// may still bring a newer one.
pub(crate) fn owed_checks(p: &mut Poster<'_>, id: &CardId, ctx: Ctx<'_>) {
    let Some(c) = p.card(id).filter(|c| c.stage == Stage::Checks && !c.paused) else { return };
    let check = |w: &Purpose| matches!(w, Purpose::Check { card, .. } if card == id);
    let waiting = c.gates.checks_waiting.is_some() || c.gates.slot_wait.is_some();
    let held = c.failed_job.as_ref().is_some_and(|w| !check(w));
    if waiting
        || held
        || crate::queue::refresh::pending(p, check)
        || crate::agents::checkout::head_coming(p, id)
        || crate::sandbox::work::awaits_clone(p, &c)
    {
        return;
    }
    start_checks(p, c, ctx);
}

/// Runs the head's checks, then its verification; with no checks, its verification at once (fac-652). A stopped card's
/// wait for its `resume`.
pub fn start_checks(p: &mut Poster<'_>, mut card: Card, ctx: Ctx<'_>) {
    let Some(head) = card.head.clone() else { return };
    if card.paused {
        card.stage = Stage::Checks;
        (card.gates.checking, card.gates.checks_waiting) = (None, Some(head));
        return p.put_card(card);
    }
    card.gates.checks_waiting = None;
    if !has_checks(&card, ctx) {
        return passed(p, card, ctx);
    }
    card.stage = Stage::Checks;
    card.gates.checking = Some(head.clone());
    let fork = card.fork.clone().unwrap_or_else(|| head.clone());
    let id = card.id.clone();
    let waits = crate::sandbox::work::awaits_clone(p, &card);
    p.put_card(card);
    asks::close(p, id.as_str(), &[AskKind::Checks]);
    if waits {
        return;
    }
    crate::queue::leases::start_job(p, Purpose::Check { card: id, head, fork }, ctx);
}

/// What a run of the checks says of its commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    Passed,
    /// The findings its report names.
    Findings(usize),
    /// A plain command's exit.
    Failed(i32),
}

/// What a checks run found, or why it can't be trusted (4.7.5).
pub(crate) fn verdict(run: &CheckRun, project: &str, ctx: Ctx<'_>) -> Result<Found, String> {
    if run.is_plain() {
        return crate::queue::run_faults::plain(run, project, ctx);
    }
    if run.folder_dirty {
        return Err("the checks folder has uncommitted changes".into());
    }
    if run.folder_moved {
        return Err("the checks folder moved while they ran".into());
    }
    match report_verdict(run.exit, run.report.as_ref(), &run.located) {
        Ok(0) => Ok(Found::Passed),
        Ok(n) => Ok(Found::Findings(n)),
        Err(why) => Err(match &run.failure_output {
            Some(words) => format!("{why}\n{words}"),
            None => why,
        }),
    }
}

/// Why a checks run's exit and report can't be trusted (4.7.5), or its findings' count: the gate's,
/// and `mork test --checks`'s (fac-165). `located` is each finding's place in the clone.
pub fn report_verdict(
    exit: Option<i32>,
    report: Option<&Value>,
    located: &[Result<String, String>],
) -> Result<usize, String> {
    let Some(report) = report else { return Err("they wrote no report".into()) };
    let status = report.get("status").and_then(Value::as_i64);
    let Some(findings) = report.get("findings").and_then(Value::as_array).map(Vec::len) else {
        return Err("their report has no findings list".into());
    };
    match exit {
        Some(code) if status != Some(i64::from(code)) => Err(format!("their status isn't their exit ({code})")),
        Some(0) if findings > 0 => Err("exit 0 naming findings".into()),
        Some(0) => Ok(0),
        Some(1) if findings == 0 => Err("exit 1 naming nothing".into()),
        Some(1) => match located.iter().find_map(|l| l.as_ref().err()) {
            Some(why) => Err(format!("a finding outside the clone: {why}")),
            None => Ok(findings),
        },
        Some(code) => Err(format!("exit {code}")),
        None => Err("they were stopped".into()),
    }
}

/// A known secret stops this submission before project checks can print its line.
pub(crate) fn secret_found(p: &mut Poster<'_>, mut card: Card, purpose: &Purpose, hit: &str, ctx: Ctx<'_>) {
    let words = format!("Checks found {hit}. Remove the credential from the candidate's history.");
    if let Purpose::Check { head, .. } = purpose {
        if card.head.as_ref() == Some(head) && card.gates.checking.as_ref() == Some(head) {
            card.gates.checking = None;
            super::fixes::send_back(p, card, &words);
        }
    } else if !crate::queue::candidates::stale(p, &card, purpose) {
        if crate::reviews::gate::entry(&card) {
            crate::queue::members::hold(p, card, purpose.clone(), AskKind::Checks, &words);
        } else {
            crate::queue::members::leave(p, card, "checks found a secret", &words, ctx);
        }
    }
}

/// Keeps what the head's passed checks are credited to, and their report.
pub(crate) fn keep_pass(card: &mut Card, run: &CheckRun, base: &Sha) {
    card.gates.pass = super::check_pass::earned(run, base);
    card.checks_output = run.report.as_ref().map(Value::to_string);
}

/// A checks run ended (4.7.3–4.7.6).
pub fn check_ended(p: &mut Poster<'_>, mut card: Card, run: CheckRun, fork: &Sha, ctx: Ctx<'_>) {
    // Stale: the new head is checked instead.
    if card.head.as_ref() != Some(&run.head) || card.gates.checking.as_ref() != Some(&run.head) {
        return;
    }
    card.gates.checking = None;
    let id = card.id.clone();
    let found = verdict(&run, card.project.as_str(), ctx);
    runs::checked(p, &card, &run, &found, false);
    let tied = runs::checks_tied(&card, &run);
    if let Some(why) = &run.void {
        return super::fixes::send_back(p, card, &runs::void_words("the checks", why, tied));
    }
    match found {
        Ok(Found::Passed) => {
            keep_pass(&mut card, &run, fork);
            // The settings changed while they ran: what they would be now runs instead.
            if !super::check_pass::head_stands(p, &card, ctx) {
                return start_checks(p, card, ctx);
            }
            passed(p, card, ctx);
        }
        Ok(Found::Failed(code)) => {
            p.put_card(card.clone());
            let tied = runs::ran_there(&card, "\n\nThey", tied, ".");
            let failed = super::fixes::failed_text(&run, code);
            super::fixes::send_back(p, card, &format!("Fix what fails the checks\n\n{failed}{tied}"));
        }
        Ok(Found::Findings(n)) => {
            p.put_card(card.clone());
            let tied = runs::ran_there(&card, "\n\nThey", tied, ".");
            let found = super::fixes::findings_text(&run);
            super::fixes::send_back(p, card, &format!("Fix the checks' findings below ({n})\n\n{found}{tied}"));
        }
        Err(why) => {
            card.gates.checks_waiting = Some(run.head.clone());
            let tied = runs::ran_there(&card, ". They", tied, "");
            p.put_card(card);
            let at = run.head.short();
            let text = format!("the checks on {at} can't be trusted: {why}; /resume runs them again{tied}");
            asks::raise(p, Raise::new(id.as_str(), AskKind::Checks, Color::Red, text));
        }
    }
}

// Its head passed its gates, its checks or none configured: an own card's verification starts (fac-652).
pub(crate) fn passed(p: &mut Poster<'_>, mut card: Card, ctx: Ctx<'_>) {
    card.gates.passed.clone_from(&card.head);
    train(p, card, ctx);
}

/// The card is ready (4.10): an own card's verification starts at once, no `/merge` waited for (fac-68,
/// decision 3), then its merge queue; on Bitbucket it publishes once its verification passed (fac-375).
pub(super) fn train(p: &mut Poster<'_>, mut card: Card, ctx: Ctx<'_>) {
    let head = card.head.clone();
    card.stage = Stage::Ready;
    p.put_card(card.clone());
    // A colleague's PR never reaches here: its review is its own (FAC-23).
    let (Some(_), Mode::Full) = (head, card.mode) else { return };
    crate::queue::members::enter(p, card, ctx);
}
