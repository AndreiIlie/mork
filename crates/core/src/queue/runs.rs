//! A candidate's verification (fac-375): its checks, then its review round and its whole suite at once on the same
//! commit, both results returned together; made again at the merge queue's front, its checks and suite alone.

use mork_types::ask::AskKind;
use mork_types::card::{Candidate, Card, Landing};
use mork_types::config::{Config, ReviewKind};
use mork_types::landing::HeldRound;
use mork_types::lease::Pass;
use mork_types::review::test_changes::TestChanges;
use mork_types::suites::SuiteNews;
use mork_types::work::{CheckRun, FinalRun, Purpose};
use mork_types::{CardId, Sha};

use super::candidates::{current, stale};
use super::members::{hold, say};
use super::run_faults::{infra, unchanged};
use super::train::maintain;
use crate::container::{clones, runs as contained, verify};
use crate::decide::Ctx;
use crate::lifecycle::check_pass::{earned, stands};
use crate::lifecycle::gates::{Found, has_checks, verdict};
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
    // The submitted head's own pass counts when the candidate is that head and it was checked against the same base.
    let pass = c.gates.pass.clone().filter(|x| x.base == on);
    if !stands(p, &c, pass.as_ref(), &commit, ctx) {
        return start(p, c, k, on, true, None, ctx);
    }
    let saved = c.checks_output.as_deref().filter(|_| pass.is_some());
    let report: Option<serde_json::Value> = saved.and_then(|s| serde_json::from_str(s).ok());
    checked(p, c, Candidate { pass, ..k }, &on, test_changes(report.as_ref()), ctx);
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

/// Whether nothing its candidate's checks ran with has changed since they passed, or the project has none.
pub(super) fn checks_stand(p: &Poster<'_>, c: &Card, k: &Candidate, ctx: Ctx<'_>) -> bool {
    let pass = k.pass.as_ref().filter(|x| x.base == k.on);
    k.commit.as_ref().is_some_and(|commit| stands(p, c, pass, commit, ctx))
}

// Its checks passed with something else than what they would run with now: they run again, but for a builder's in a clone
// made anew, since the last run's output may still be in the old one.
fn recheck(p: &mut Poster<'_>, mut c: Card, k: Candidate, ctx: Ctx<'_>) {
    let on = k.on.clone();
    let k = Candidate { checked: false, pass: None, ..k };
    let Some(commit) = k.commit.clone() else { return };
    if clones::by_builder(&c) {
        return start(p, c, k, on, true, None, ctx);
    }
    let (card, clone, apart) = (c.id.clone(), k.clone, k.apart);
    c.landing = Some(Landing::Test(k));
    let run = Purpose::TrainRun { card, commit, on, clone, checks: true, test: None, cargo_target: None, apart };
    let again = super::members::fresh_train_retry(p, &mut c, &run);
    p.put_card(c);
    if let Some(purpose) = again {
        super::leases::start_job(p, purpose, ctx);
    }
}

/// Starts a run of a candidate that was held or waited for a slot, or goes on past checks that the project no longer has.
pub(super) fn start_owed(p: &mut Poster<'_>, purpose: Purpose, ctx: Ctx<'_>) {
    if let Purpose::TrainRun { card, on, checks: true, test: None, .. } = &purpose
        && let Some(mut c) = p.card(card).filter(|c| current(c, &purpose) && !has_checks(c, ctx))
        && let Some(Landing::Test(k)) = c.landing.clone()
    {
        c.gates.slot_wait = None;
        return checked(p, c, k, on, TestChanges::default(), ctx);
    }
    super::leases::start_job(p, purpose, ctx);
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
    if checks && !has_checks(&c, ctx) {
        return checked(p, c, k, &on, TestChanges::default(), ctx);
    }
    let (card, clone, apart) = (c.id.clone(), k.clone, k.apart);
    let cargo_target = cargo_target(p, &c, &k);
    job(p, c, k, Purpose::TrainRun { card, commit, on, clone, checks, test, cargo_target, apart }, ctx);
}

fn cargo_target(p: &Poster<'_>, c: &Card, k: &Candidate) -> Option<mork_types::ProjectId> {
    // A run in a container shares no build folder with another's.
    (k.cargo && !outside_review(p.state, c) && !clones::owns(c)).then(|| c.project.clone())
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
    // A post-suite recheck or a PR entry keeping its failed round asks no round; its suite still runs (fac-350).
    let kept = std::mem::take(&mut k.recheck) || gate::keeps(p, &c, k.review_changes.as_ref());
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
    let (card, clone, on, apart) = (c.id.clone(), k.clone, on.clone(), k.apart);
    let cargo_target = cargo_target(p, &c, &k);
    let purpose = Purpose::TrainRun { card, commit, on, clone, checks: true, test: None, cargo_target, apart };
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
        if let Some(tied) = contained::suite_tied(run, test) {
            let text = format!("The suite passed in {}: {tied}.", contained::place(&c));
            say(p, &c.id, "the suite passed", &text);
        }
    }
    tested(p, c, k, None, ctx);
}

fn suite_result(p: &mut Poster<'_>, c: &Card, k: &Candidate, run: &FinalRun, test: &str, passed: bool) {
    let mut data = serde_json::json!({"passed": passed, "head": c.head, "commit": k.commit});
    contained::tie_data(&mut data, run, Some(test));
    p.journal("suite.result", Some(c.id.as_str()), data);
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
    let checks = run.checks.as_ref().map(|r| verdict(r, c.project.as_str(), ctx));
    let Some(mut c) = in_container(p, c, &k, purpose, &run, checks.as_ref(), ctx) else { return };
    let checks_tied = run.checks.as_ref().and_then(|r| contained::checks_tied(&c, r));
    if let Some(Err(why)) = &checks {
        let tied = contained::ran_there(&c, ". They", checks_tied, "");
        let words = format!("the checks on {} can't be trusted: {why}{tied}", commit.short());
        let again = anew(p, &mut c, purpose, &run);
        return hold(p, c, again, AskKind::Checks, &words);
    }
    if !clones::by_builder(&c)
        && let Err(why) = unchanged(&run, &commit, &tree)
    {
        contained::suite_uncounted(p, &c, purpose, &run, "void");
        let tied = contained::ran_there(&c, ". It", contained::run_tied(purpose, &run), "");
        let again = anew(p, &mut c, purpose, &run);
        return hold(p, c, again, AskKind::Error, &format!("its run's result is discarded: {why}{tied}"));
    }
    let report = run.checks.as_ref().and_then(|r| r.report.as_ref());
    let mut failures = Vec::new();
    if let (Some(Ok(Found::Failed(code))), Some(checks)) = (&checks, &run.checks) {
        let tied = contained::ran_there(&c, "\n\nThey", checks_tied, ".");
        failures.push(format!("{}{tied}", crate::lifecycle::fixes::failed_text(checks, *code)));
    } else if let (Some(Ok(Found::Findings(n))), Some(report)) = (&checks, report) {
        // The round selects its bar when asked, so keep the entry's complete report until then.
        let tied = contained::ran_there(&c, "\n\nThey", checks_tied, ".");
        let found = format!("The checks found {n}:\n{report}{tied}");
        failures.push(if gate::entry(&c) { report.to_string() } else { found });
    }
    if let Some(words) = infra(c.project.as_str(), &run, ctx) {
        contained::suite_uncounted(p, &c, purpose, &run, "untrusted");
        let tied = contained::ran_there(&c, ". It", contained::run_tied(purpose, &run), "");
        let again = anew(p, &mut c, purpose, &run);
        return hold(p, c, again, AskKind::Error, &format!("{words}{tied}"));
    }
    if let Some(words) = failed_install(p, &mut c, &k, &run) {
        k.install_failed = true;
        failures.push(words);
    } else if clones::by_builder(&c) {
        // It installed there first, so an install that failed on its own before is answered.
        crate::decide::jobs::answered(p, &Purpose::Install { card: c.id.clone(), cloned: None });
    }
    failures.extend(record_suite_failure(p, &mut c, &mut k, purpose, &run));
    let project = c.project.clone();
    dispatch_run(p, c, k, purpose, &run, failures, ctx);
    maintain(p, project.as_str(), ctx);
}

// What `/resume` runs after a held run: in a clone made anew once a plain command left its output there, and always in a
// new verification container.
fn anew(p: &mut Poster<'_>, c: &mut Card, purpose: &Purpose, run: &FinalRun) -> Purpose {
    let plain = !clones::owns(c) && run.checks.as_ref().is_some_and(CheckRun::is_plain);
    let again = if plain || verify::serves(c) { super::members::fresh_train_retry(p, c, purpose) } else { None };
    again.unwrap_or_else(|| purpose.clone())
}

// A container card's run: its checks are recorded, and a void one sends the card back, which leaves nothing to weigh:
// only its builder can clean its clone. A run in any other clone is weighed as it is.
fn in_container(
    p: &mut Poster<'_>,
    mut c: Card,
    k: &Candidate,
    purpose: &Purpose,
    run: &FinalRun,
    found: Option<&Result<Found, String>>,
    ctx: Ctx<'_>,
) -> Option<Card> {
    // After an install that failed nothing else ran, and its own words say what it left.
    let weighed = clones::by_builder(&c) && run.install.is_none();
    let void = contained::void(&run.before, &run.after, &run.head).filter(|_| weighed);
    if let (Some(checks), Some(found)) = (&run.checks, found) {
        let same = k.commit.as_ref().zip(k.tree.as_ref()).is_none_or(|(at, tree)| unchanged(run, at, tree).is_ok());
        contained::checked(p, &c, checks, found, verify::serves(&c) && !same);
        if clones::by_builder(&c) && *found == Ok(Found::Passed) && void.is_none() {
            crate::lifecycle::gates::keep_pass(&mut c, checks, &k.on);
        }
    }
    let Some(why) = void else { return Some(c) };
    let project = c.project.clone();
    contained::suite_uncounted(p, &c, purpose, run, "void");
    let words = contained::void_words("your card's candidate", &why, contained::run_tied(purpose, run));
    if k.round.is_some() {
        // Its review round failed meanwhile and waited for this run: the builder gets both.
        complete(p, c, Candidate { failure: Some(words), ..k.clone() }, ctx);
    } else {
        super::members::leave(p, c, "its run was void", &words, ctx);
    }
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
        tied = contained::ran_there(c, "\n\nIt", contained::suite_tied(run, test), ".");
    }
    k.failing = run.failing.clone().unwrap_or_default();
    Some(format!("The suite failed (exit {code}):\n{}{tied}", run.output))
}

fn dispatch_run(
    p: &mut Poster<'_>,
    mut c: Card,
    mut k: Candidate,
    purpose: &Purpose,
    run: &FinalRun,
    failures: Vec<String>,
    ctx: Ctx<'_>,
) {
    verify::image_ran(&mut c, &mut k, purpose, run);
    let flags = test_changes(run.checks.as_ref().and_then(|r| r.report.as_ref()));
    let commit = k.commit.as_ref().map_or("?", Sha::as_str);
    let what = if k.queue { "The merge queue's run of its candidate" } else { "The run of its candidate" };
    let failure = Some(format!("{what} {commit} (its head merged onto {}) failed.\n\n{}", k.on, failures.join("\n\n")));
    match (failures.is_empty(), purpose) {
        // Its checks passed: its review round and its suite are next, side by side (fac-375).
        (true, Purpose::TrainRun { on, test: None, .. }) if !k.checked => {
            let k = Candidate { pass: run.checks.as_ref().and_then(|r| earned(r, on)), ..k };
            if checks_stand(p, &c, &k, ctx) {
                checked(p, c, k, on, flags, ctx);
            } else {
                recheck(p, c, k, ctx);
            }
        }
        // An entry's checks found something: its round weighs what they say, or the operator's approval (fac-356).
        // A failed install never ran checks, so it fails verification instead of entering `checked()` (fac-998).
        (false, Purpose::TrainRun { on, test: None, .. }) if !k.checked && !k.install_failed && gate::entry(&c) => {
            c.checks_output = Some(failures.join("\n\n"));
            verify::clear_approvals(p, &mut c, &mut k);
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
    let code = install.exit.filter(|e| *e != 0 || install.changed.is_some())?;
    c.news = (!run.logs.is_empty()).then(|| SuiteNews { logs: run.logs.clone() });
    let mut data = serde_json::json!({"head": c.head, "commit": k.commit, "exit": code});
    contained::tie_data(&mut data, run, install.command.as_deref());
    p.journal("install.failed", Some(c.id.as_str()), data);
    let changed = install.changed.as_ref().map(|what| format!("; {what}")).unwrap_or_default();
    let tied = install.command.as_deref().and_then(|cmd| contained::suite_tied(run, cmd));
    let tied = contained::ran_there(c, "\n\nIt", tied, ".");
    Some(format!("The install failed (exit {code}{changed}):\n{}{tied}", install.output))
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
        if k.failure.is_none() && verify::needs_recheck(&c) && !checks_stand(p, &c, &k, ctx) {
            return recheck(p, c, Candidate { recheck: true, ..k }, ctx);
        }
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
        None if k.failure.is_none() && !checks_stand(p, &c, &k, ctx) => recheck(p, c, k, ctx),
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
