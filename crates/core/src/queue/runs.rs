//! A candidate's verification (fac-375): its checks, then its review round and its whole suite at once on the same
//! commit, both results returned together; made again at the merge queue's front, its checks and suite alone.

use mork_types::ask::{AskKind, Color};
use mork_types::card::{Candidate, Card, Landing};
use mork_types::config::{Config, ReviewKind};
use mork_types::landing::HeldRound;
use mork_types::lease::Pass;
use mork_types::review::test_changes::TestChanges;
use mork_types::suites::SuiteNews;
use mork_types::work::{FinalRun, Purpose};
use mork_types::{CardId, Sha};

use super::candidates::stale;
use super::members::{hold, say};
use super::run_faults::{infra, unchanged};
use super::train::maintain;
use crate::container::{clones, runs as contained};
use crate::decide::Ctx;
use crate::messages::asks::{self, Raise};
use crate::post::Poster;
use crate::reviews::gate;
use crate::state::{Change, State};

pub(crate) const NO_SUITE: &str = "no suite configured";

pub(crate) fn configured_suite<'a>(card: &Card, config: &'a Config) -> Option<&'a str> {
    config.projects.get(&card.project).map(|p| p.test.as_str()).filter(|test| !test.trim().is_empty())
}

/// Whether a card is a PR's entry, ours or a colleague's.
pub fn pr_entry(c: &Card) -> bool {
    gate::entry(c) && c.pr.is_some()
}

/// Its candidate made: its checks run, unless the candidate is its head and they passed on it.
pub(crate) fn run(p: &mut Poster<'_>, c: Card, k: Candidate, on: Sha, ctx: Ctx<'_>) {
    let Some(commit) = k.commit.clone() else { return };
    let report: Option<serde_json::Value> = c.checks_output.as_deref().and_then(|s| serde_json::from_str(s).ok());
    let stand = report.as_ref().is_some_and(|r| r["base"].as_str() == Some(on.as_str()))
        && c.head.as_ref() == Some(&commit)
        && crate::lifecycle::gates::checks_stand(p, &c, ctx);
    if k.checked || stand || !crate::lifecycle::gates::has_checks(&c, ctx) {
        let flags = test_changes(report.as_ref().filter(|_| stand));
        return checked(p, c, k, &on, flags, ctx);
    }
    start(p, c, k, on, true, None, ctx);
}

fn test_changes(report: Option<&serde_json::Value>) -> TestChanges {
    let Some(report) = report else { return TestChanges::default() };
    let Some(entries) = report["test_changes"].as_array() else { return TestChanges::default() };
    let flags: Vec<_> = entries.iter().filter_map(|flag| flag.as_str().map(str::to_owned)).collect();
    let keys = report["test_change_keys"]
        .as_array()
        .filter(|keys| keys.len() == flags.len() && flags.len() == entries.len())
        .map(|keys| keys.iter().map(|key| key.as_str().unwrap_or_default().to_owned()).collect())
        .unwrap_or_default();
    TestChanges { flags, keys }
}

// A run of its candidate: its checks against `on`, or its suite, walled.
pub(super) fn start(
    p: &mut Poster<'_>,
    c: Card,
    k: Candidate,
    on: Sha,
    checks: bool,
    test: Option<String>,
    ctx: Ctx<'_>,
) {
    let Some(commit) = k.commit.clone() else { return };
    let (card, clone) = (c.id.clone(), k.clone);
    let cargo_target = cargo_target(p, &c, &k);
    job(p, c, k, Purpose::TrainRun { card, commit, on, clone, checks, test, cargo_target }, ctx);
}

fn cargo_target(p: &Poster<'_>, c: &Card, k: &Candidate) -> Option<mork_types::ProjectId> {
    (k.cargo && !outside_review(p.state, c)).then(|| c.project.clone())
}

fn job(p: &mut Poster<'_>, mut c: Card, k: Candidate, purpose: Purpose, ctx: Ctx<'_>) {
    c.landing = Some(Landing::Test(k));
    p.put_card(c);
    // The command it runs is its job's, and its pass is remembered under it (M4.11).
    super::leases::start_job(p, purpose, ctx);
}

// Its checks passed: at the queue's front, its suite alone while its rounds approve all it has, else it is verified
// again; verified, its round, unless none is owed, and its suite start at once, neither waiting for the other.
fn checked(p: &mut Poster<'_>, mut c: Card, mut k: Candidate, on: &Sha, flags: TestChanges, ctx: Ctx<'_>) {
    k.checked = true;
    // No review of a container card starts yet, and none ever on the host: its suite runs alone.
    if clones::owns(&c) {
        return suite(p, c, k, ctx);
    }
    if k.queue {
        if !gate::reviewed(&c) || gate::settles(p, &c, &k.contents) || gate::declined(p, &c, on, &k.contents) {
            return suite(p, c, k, ctx);
        }
        k.queue = false;
        p.journal("merge.reverify", Some(c.id.as_str()), serde_json::json!({"base_moved": true}));
        let gates = verification_gates(&c, ctx);
        let text = format!(
            "Merging the base in changed files its review rounds approved. Its {gates} must pass again outside the merge queue. It then enters the queue at its back, or its approved PR merges while your approval stands."
        );
        say(p, &c.id, "verification started again outside the merge queue", &text);
    }
    let Some(commit) = k.commit.clone() else { return };
    // A PR entry's new head that keeps its failed round asks no round; its suite still runs (fac-350).
    let kept = gate::keeps(p, &c, k.review_changes.as_ref());
    let passed = gate::settles(p, &c, &k.contents) || gate::declined(p, &c, on, &k.contents);
    let owed = !kept && gate::reviewed(&c) && !passed;
    if let Some(rid) = gate::blocked(p, &c).filter(|_| owed) {
        return held(p, c, k, on, &rid);
    }
    let id = c.id.clone();
    c.landing = Some(Landing::Test(k.clone()));
    p.put_card(c.clone());
    // The round is asked first, so a suite waiting for a slot never holds it back.
    if owed {
        gate::ask(p, &c, &commit, on, &k.contents, flags, ctx);
    }
    if let Some(c) = p.card(&id) {
        suite(p, c, k, ctx);
    }
}

// The operator's review of its branch holds its gate's id: it holds its place, and `/resume` once that
// review is done runs its checks again, then its round and its suite.
fn held(p: &mut Poster<'_>, mut c: Card, k: Candidate, on: &Sha, rid: &CardId) {
    let Some(commit) = k.commit.clone() else { return };
    let (card, clone) = (c.id.clone(), k.clone);
    let cargo_target = cargo_target(p, &c, &k);
    let purpose = Purpose::TrainRun { card, commit, on: on.clone(), clone, checks: true, test: None, cargo_target };
    c.landing = Some(Landing::Test(Candidate { checked: false, ..k }));
    let why =
        format!("{rid}, the operator's review of its branch, is under way: its review card waits for `done {rid}`");
    hold(p, c, purpose, AskKind::Error, &why);
}

/// Its review round ended, none under way: its verification completes once its suite ended too.
pub fn reviewed(p: &mut Poster<'_>, id: &CardId, ctx: Ctx<'_>) {
    let Some(c) = p.card(id) else { return };
    let Some(Landing::Review(k)) = c.landing.clone() else { return };
    if round_open(p, &c) {
        return;
    }
    let project = c.project.clone();
    complete(p, c, k, ctx);
    maintain(p, project.as_str(), ctx);
}

/// Whether a card's review round is under way, or a failed one's proofs are still being copied: its verification
/// waits for it (fac-377).
pub fn round_open(p: &Poster<'_>, c: &Card) -> bool {
    gate::card_for(p, c).and_then(|rc| rc.review).is_some_and(|r| r.pending().is_some() || r.proofs_pending())
}

/// A failed round of our card under verification: held until its suite ends too, never cutting it short (fac-375, fac-680).
pub fn hold_round(p: &mut Poster<'_>, c: &Card, held: HeldRound, ctx: Ctx<'_>) -> bool {
    let (mut c, id) = (c.clone(), c.id.clone());
    let k = match c.landing.as_mut() {
        Some(Landing::Test(k)) if k.checked => k,
        Some(Landing::Review(k)) => k,
        _ => return false,
    };
    k.round = Some(held);
    p.put_card(c);
    reviewed(p, &id, ctx);
    true
}

/// The whole suite, unless a pass is remembered for its tree and the suite's command (FAC-9's
/// passes, 4.9.6).
pub(crate) fn suite(p: &mut Poster<'_>, c: Card, k: Candidate, ctx: Ctx<'_>) {
    let Some(tree) = k.tree.clone() else { return };
    let Some(test) = configured_suite(&c, ctx.config) else {
        say(p, &c.id, NO_SUITE, "This project has no suite configured.");
        return tested(p, c, k, None, ctx);
    };
    let image = contained::image(p.state, &c);
    let same = |x: &Pass| x.project == c.project && x.tree == tree && x.command == [test];
    // A container card whose image isn't known has no pass to compare with.
    let known = image.is_some() || !clones::owns(&c);
    if known && p.state.passes.iter().any(|x| same(x) && x.image.as_deref() == image) {
        let within = image.map(|i| format!(", in image {i}")).unwrap_or_default();
        let text = format!("The suite passed on this tree before ({tree}{within}): it isn't run again.");
        say(p, &c.id, "the suite's pass remembered", &text);
        return tested(p, c, k, None, ctx);
    }
    let on = k.on.clone();
    start(p, c, k, on, false, Some(test.to_owned()), ctx);
}

// Remembered under the command its job ran, whatever the config says now (M4.11).
pub(crate) fn suite_passed(p: &mut Poster<'_>, c: Card, k: Candidate, purpose: &Purpose, run: &FinalRun, ctx: Ctx<'_>) {
    if let Purpose::TrainRun { test: Some(test), .. } = purpose
        && run.ran
    {
        if let Some(tree) = k.tree.clone() {
            let (project, command) = (c.project.clone(), vec![test.clone()]);
            remember(p, Pass { project, tree, command, image: run.image.clone() });
        }
        suite_result(p, &c, &k, run, test, true);
        if let Some(tied) = suite_tied(run, test) {
            let text = format!("The suite passed in the builder's container: {tied}.");
            say(p, &c.id, "the suite passed", &text);
        }
    }
    tested(p, c, k, None, ctx);
}

fn suite_result(p: &mut Poster<'_>, c: &Card, k: &Candidate, run: &FinalRun, test: &str, passed: bool) {
    let mut data = serde_json::json!({"passed": passed, "head": c.head, "commit": k.commit});
    if let Some(image) = &run.image {
        (data["image"], data["command"]) = (image.as_str().into(), test.into());
    }
    p.journal("suite.result", Some(c.id.as_str()), data);
}

// What a suite in a container is tied to; none for one on the host.
fn suite_tied(run: &FinalRun, test: &str) -> Option<String> {
    run.image.as_ref().map(|image| contained::tied(run.head.as_str(), image, test))
}

/// The candidate's run: the checkout unchanged around it, its checks and its suite passed; a failure is kept for
/// its verification's end; what can't be trusted holds the card, with a red ask (decision 14).
pub fn ran(p: &mut Poster<'_>, c: Card, purpose: &Purpose, run: FinalRun, ctx: Ctx<'_>) {
    if stale(p, &c, purpose) {
        return;
    }
    let Some(Landing::Test(mut k)) = c.landing.clone() else { return };
    let (Some(commit), Some(tree)) = (k.commit.clone(), k.tree.clone()) else { return };
    // Checks that can't be trusted first: with their folder dirty nothing ran at all (4.7.2).
    let checks = run.checks.as_ref().map(crate::lifecycle::gates::verdict);
    let Some(mut c) = in_container(p, c, &k.on, &run, checks.as_ref(), ctx) else { return };
    if let Some(Err(why)) = &checks {
        let words = format!("the checks on {} can't be trusted: {why}", commit.short());
        return hold(p, c, purpose.clone(), AskKind::Checks, &words);
    }
    if let Err(why) = unchanged(&run, &commit, &tree) {
        return hold(p, c, purpose.clone(), AskKind::Error, &format!("its run's result is discarded: {why}"));
    }
    let report = run.checks.as_ref().and_then(|r| r.report.as_ref());
    let mut failures = Vec::new();
    if let (Some(Ok(n)), Some(report)) = (&checks, report)
        && *n > 0
    {
        // The round selects its bar when asked, so keep the entry's complete report until then.
        failures.push(if gate::entry(&c) { report.to_string() } else { format!("The checks found {n}:\n{report}") });
    }
    if let Some(words) = infra(c.project.as_str(), &run, ctx) {
        return hold(p, c, purpose.clone(), AskKind::Error, &words);
    }
    if let Some(words) = failed_install(p, &mut c, &k, &run) {
        k.install_failed = true;
        failures.push(words);
    } else if clones::owns(&c) {
        // It installed there first, so an install that failed on its own before is answered.
        crate::decide::jobs::answered(p, &Purpose::Install { card: c.id.clone(), cloned: None });
    }
    failures.extend(record_suite_failure(p, &mut c, &mut k, purpose, &run));
    let project = c.project.clone();
    dispatch_run(p, c, k, purpose, &run, failures, ctx);
    maintain(p, project.as_str(), ctx);
}

// A container card's run: its checks are recorded, and a void one sends the card back, which leaves nothing to weigh:
// only its builder can clean its clone. A host card's is weighed as it is.
fn in_container(
    p: &mut Poster<'_>,
    mut c: Card,
    on: &Sha,
    run: &FinalRun,
    found: Option<&Result<usize, String>>,
    ctx: Ctx<'_>,
) -> Option<Card> {
    if !clones::owns(&c) {
        return Some(c);
    }
    if let (Some(checks), Some(found)) = (&run.checks, found) {
        contained::checked(p, &c, checks, found);
        if *found == Ok(0) {
            crate::lifecycle::gates::keep_pass(&mut c, checks, on);
        }
    }
    let Some(why) = contained::void(&run.before, &run.after, &run.head) else { return Some(c) };
    let project = c.project.clone();
    super::members::leave(p, c, "its run was void", &contained::void_words("your card's candidate", &why), ctx);
    maintain(p, project.as_str(), ctx);
    None
}

fn record_suite_failure(
    p: &mut Poster<'_>,
    c: &mut Card,
    k: &mut Candidate,
    purpose: &Purpose,
    run: &FinalRun,
) -> Option<String> {
    let (true, Some(code)) = (run.ran, run.exit.filter(|e| *e != 0)) else { return None };
    // Its log's copies, for each delivery of its news to name.
    c.news = (!run.logs.is_empty()).then(|| SuiteNews { logs: run.logs.clone() });
    let mut tied = String::new();
    if let Purpose::TrainRun { test: Some(test), .. } = purpose {
        suite_result(p, c, k, run, test, false);
        tied = suite_tied(run, test).map(|t| format!("\n\nIt ran in your container: {t}.")).unwrap_or_default();
    }
    k.failing = run.failing.clone().unwrap_or_default();
    Some(format!("The suite failed (exit {code}):\n{}{tied}", run.output))
}

fn dispatch_run(
    p: &mut Poster<'_>,
    mut c: Card,
    k: Candidate,
    purpose: &Purpose,
    run: &FinalRun,
    failures: Vec<String>,
    ctx: Ctx<'_>,
) {
    let flags = test_changes(run.checks.as_ref().and_then(|r| r.report.as_ref()));
    let commit = k.commit.as_ref().map_or("?", Sha::as_str);
    let what = if k.queue { "The merge queue's run of its candidate" } else { "The run of its candidate" };
    let failure = Some(format!("{what} {commit} (its head merged onto {}) failed.\n\n{}", k.on, failures.join("\n\n")));
    match (failures.is_empty(), purpose) {
        // Its checks passed: its review round and its suite are next, side by side (fac-375).
        (true, Purpose::TrainRun { on, test: None, .. }) if !k.checked => {
            checked(p, c, k, on, flags, ctx);
        }
        // An entry's checks found something: its round weighs what they say, or the operator's approval (fac-356).
        // A failed install never ran checks, so it fails verification instead of entering `checked()` (fac-998).
        (false, Purpose::TrainRun { on, test: None, .. }) if !k.checked && !k.install_failed && gate::entry(&c) => {
            c.checks_output = Some(failures.join("\n\n"));
            checked(p, c, k, on, flags, ctx);
        }
        (true, _) => suite_passed(p, c, k, purpose, run, ctx),
        (false, _) => tested(p, c, k, failure, ctx),
    }
}

// A failed install is told and journaled as its own, never as a suite's result (fac-970); one that couldn't
// run was held before.
fn failed_install(p: &mut Poster<'_>, c: &mut Card, k: &Candidate, run: &FinalRun) -> Option<String> {
    let install = run.install.as_ref()?;
    let code = install.exit.filter(|e| *e != 0)?;
    // Its log's copies, for each delivery of its news to name.
    c.news = (!run.logs.is_empty()).then(|| SuiteNews { logs: run.logs.clone() });
    let data = serde_json::json!({"head": c.head, "commit": k.commit, "exit": code});
    p.journal("install.failed", Some(c.id.as_str()), data);
    Some(format!("The install failed (exit {code}):\n{}", install.output))
}

// Its suite ended, or none was owed: its verification completes once no round is under way (fac-375).
fn tested(p: &mut Poster<'_>, mut c: Card, mut k: Candidate, failure: Option<String>, ctx: Ctx<'_>) {
    k.failure = failure;
    if round_open(p, &c) {
        c.landing = Some(Landing::Review(k));
        return p.put_card(c);
    }
    complete(p, c, k, ctx);
}

// Both its round and its suite ended: an entry reports; our card, all passed, is verified; anything failed goes to
// its foreman at once, all of it in one request. A round asked since decides first.
fn complete(p: &mut Poster<'_>, mut c: Card, k: Candidate, ctx: Ctx<'_>) {
    if gate::entry(&c) {
        let failure = k.failure.clone();
        return super::entries::finish(p, c, k, failure, ctx);
    }
    let at = k.commit.as_ref().map_or("?", |x| x.short()).to_owned();
    let why = |has_round: bool, has_fail: bool| match (has_round, has_fail) {
        (true, true) => format!("its review round and its candidate's run on {at} failed"),
        (true, false) => format!("its review round on {at} failed"),
        _ => format!("its candidate's run on {at} failed"),
    };
    match k.round {
        Some(HeldRound::Triage(mut held)) => {
            let reason = why(true, k.failure.is_some());
            held.suite_failure = k.failure;
            held.from_verification = true;
            held.tip = Some(k.on).or_else(|| super::order::base_on(p, c.project.as_str()));
            crate::reviews::triage::leave_for_triage(p, c, held, &reason, ctx);
        }
        // Its image or their command changed since its checks passed.
        None if k.failure.is_none() && clones::owns(&c) && !crate::lifecycle::gates::checks_stand(p, &c, ctx) => {
            let on = k.on.clone();
            start(p, c, Candidate { checked: false, ..k }, on, true, None, ctx);
        }
        None if k.failure.is_none() && clones::owns(&c) => unreviewed(p, c, k),
        None if k.failure.is_none() => {
            let declined = gate::declined(p, &c, &k.on, &k.contents);
            if k.queue || !gate::reviewed(&c) || gate::approves(p, &c, &k.contents) || declined {
                return super::train::verified(p, c, k, ctx);
            }
            c.landing = Some(Landing::Review(k));
            p.put_card(c);
        }
        other => {
            let id = c.id.clone();
            let round_text = match other {
                Some(HeldRound::Text { text }) => Some(text),
                Some(HeldRound::Triage(_)) | None => None,
            };
            let reason = why(round_text.is_some(), k.failure.is_some());
            let text = round_text.iter().chain(&k.failure).cloned().collect::<Vec<_>>().join("\n\n");
            super::members::leave(p, c, &reason, &text, ctx);
            super::suite_news::told(p, &id);
        }
    }
}

// A container card that passed all that runs before its review waits here: no review of it runs in a container yet,
// and none ever on the host.
fn unreviewed(p: &mut Poster<'_>, mut c: Card, k: Candidate) {
    let id = c.id.clone();
    let commit = k.commit.as_ref().map_or("?", Sha::as_str).to_owned();
    let image = contained::image(p.state, &c).unwrap_or("unknown").to_owned();
    c.landing = Some(Landing::Review(k));
    p.put_card(c);
    let text = format!(
        "{id} passed all that runs before its review, on commit {commit} in image {image}, but this build of Mork can't \
         review a card whose seats run in containers yet: no review of it started, in a container or on the host. The \
         card waits here; `resume {id}` says this again."
    );
    asks::raise(p, Raise::new(id.as_str(), AskKind::Checks, Color::Red, text));
}

/// `resume` of a card that waits for the review it can't have yet says so again, once what no longer stands ran again.
pub(crate) fn resumed(p: &mut Poster<'_>, id: &CardId, ctx: Ctx<'_>) {
    let Some(c) = p.card(id).filter(clones::owns) else { return };
    if let Some(Landing::Review(k)) = c.landing.clone() {
        complete(p, c, k, ctx);
    }
}

// FAC-9's pass, by project, tree, the suite's command it ran (4.9.6, M4.11) and the image it ran in, if any.
fn remember(p: &mut Poster<'_>, pass: Pass) {
    let known = p.state.passes.contains(&pass) || p.other.iter().any(|x| matches!(x, Change::AddPass(x) if *x == pass));
    if !known {
        p.other.push(Change::AddPass(pass));
    }
}

pub(crate) fn verification_gates(c: &Card, ctx: Ctx<'_>) -> &'static str {
    if configured_suite(c, ctx.config).is_some() { "review round and suite" } else { "review round" }
}

/// Whether a card is an outside review's entry, a colleague's PR or any branch's (fac-847).
pub fn outside_review(state: &State, c: &Card) -> bool {
    gate::entry(c) && gate::kind(state, c) == ReviewKind::Outside
}
