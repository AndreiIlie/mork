//! A candidate's verification (fac-375): its checks, then its review round and its whole suite at once on the same
//! commit, both results returned together; made again at the merge queue's front, its checks and suite alone.

use mork_types::ask::AskKind;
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
use super::train::maintain;
use crate::decide::Ctx;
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
    job(p, c, k, Purpose::TrainRun { card, commit, on, clone, checks, test, unwalled: false, cargo_target }, ctx);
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
    let gated = crate::lifecycle::plat::gated(&c, &k.contents, ctx.config).into_owned();
    if k.queue {
        if !gate::reviewed(&c) || gate::settles(p, &c, &gated) || gate::declined(p, &c, on, &gated) {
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
    let passed = gate::settles(p, &c, &gated) || gate::declined(p, &c, on, &gated);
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
    let purpose = Purpose::TrainRun {
        card,
        commit,
        on: on.clone(),
        clone,
        checks: true,
        test: None,
        unwalled: false,
        cargo_target,
    };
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
pub(crate) fn suite(p: &mut Poster<'_>, c: Card, mut k: Candidate, ctx: Ctx<'_>) {
    let Some(tree) = k.tree.clone() else { return };
    let Some(test) = configured_suite(&c, ctx.config) else {
        say(p, &c.id, NO_SUITE, "This project has no suite configured.");
        return tested(p, c, k, None, ctx);
    };
    if let Some(walled_only) = remembered(p, &c, &tree, test, ctx) {
        k.walled_only = walled_only;
        let text = if walled_only {
            format!(
                "Only the suite's walled phase passed on this tree before ({tree}): it isn't run again, and its host wall tests were skipped for this outside review."
            )
        } else {
            format!("The suite passed on this tree before ({tree}): it isn't run again.")
        };
        say(p, &c.id, "the suite's pass remembered", &text);
        return tested(p, c, k, None, ctx);
    }
    let on = k.on.clone();
    start(p, c, k, on, false, Some(test.to_owned()), ctx);
}

// The pass remembered for its tree that this card takes, and whether it proved the walled phase alone: only an
// outside review takes that one, as every other card on Mork's own project owes both phases (fac-847).
fn remembered(p: &Poster<'_>, c: &Card, tree: &str, test: &str, ctx: Ctx<'_>) -> Option<bool> {
    let known = |mark: Option<&str>| {
        let command: Vec<String> = std::iter::once(test).chain(mark).map(str::to_owned).collect();
        p.state.passes.iter().any(|x| x.project == c.project && x.tree == tree && x.command == command)
    };
    if known(walls_owed(c.project.as_str(), ctx).then_some(WALLS)) {
        return Some(false);
    }
    (walled_only_for(p.state, c, ctx) && known(Some(WALLED_ONLY))).then_some(true)
}

// A legacy success leaves wall-test records unproven, so it owes an explicit walled run.
// Mork's cache entry proves both phases on the same candidate (fac-65), an outside review's its walled one (fac-847).
pub(crate) fn suite_passed(
    p: &mut Poster<'_>,
    c: Card,
    mut k: Candidate,
    purpose: &Purpose,
    run: &FinalRun,
    ctx: Ctx<'_>,
) {
    let Purpose::TrainRun { card, commit, on, clone, test: Some(test), unwalled, .. } = purpose else {
        return tested(p, c, k, None, ctx);
    };
    if !run.ran {
        return tested(p, c, k, None, ctx);
    }
    let phase = run.phase.as_deref();
    k.walled_only = !*unwalled && phase == Some("walled") && walled_only_for(p.state, &c, ctx);
    // A pass counts at once off Mork's own project, after a run outside every wall's unwalled phase, or for an outside
    // review's walled phase; any other owes the wall tests its walled phase recorded, or its walled phase again.
    if !k.walled_only && walls_owed(c.project.as_str(), ctx) && (!*unwalled || phase != Some("unwalled")) {
        // A recovered legacy run made no wall-test records: only an explicit walled pass owes host work.
        let unwalled = !*unwalled && phase == Some("walled");
        let (card, commit, on, clone, test) = (card.clone(), commit.clone(), on.clone(), *clone, Some(test.clone()));
        let cargo_target = cargo_target(p, &c, &k);
        return job(
            p,
            c,
            k,
            Purpose::TrainRun { card, commit, on, clone, checks: false, test, unwalled, cargo_target },
            ctx,
        );
    }
    // Remembered under the command its job ran, whatever the config says now (M4.11).
    let mut command = vec![test.clone()];
    if *unwalled {
        command.push(WALLS.to_owned());
    } else if k.walled_only {
        command.push(WALLED_ONLY.to_owned());
    }
    if let Some(tree) = k.tree.clone() {
        remember(p, &c, &tree, command);
    }
    suite_result(p, &c, &k, true, *unwalled);
    tested(p, c, k, None, ctx);
}

// Its journal row names the phases it covers, and an outside review's skipped host phase (fac-847).
fn suite_result(p: &mut Poster<'_>, c: &Card, k: &Candidate, passed: bool, unwalled: bool) {
    let phases: &[&str] = match (passed, unwalled) {
        (true, true) => &["walled", "unwalled"],
        (false, true) => &["unwalled"],
        (_, false) => &["walled"],
    };
    let mut data = serde_json::json!({"passed":passed,"head":c.head,"commit":k.commit,"phases":phases});
    if k.walled_only {
        data["walled_only"] = serde_json::json!(true);
    }
    p.journal("suite.result", Some(c.id.as_str()), data);
}

// What a failed suite run is called: its wall tests outside the wall, an outside review's walled phase, or the suite.
fn failed_suite(p: &Poster<'_>, c: &Card, unwalled: bool, ctx: Ctx<'_>) -> &'static str {
    if unwalled {
        "The suite's wall tests, outside the wall,"
    } else if walled_only_for(p.state, c, ctx) {
        "The suite's walled phase"
    } else {
        "The suite"
    }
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
    if let Some(Err(why)) = &checks {
        let words = format!("the checks on {} can't be trusted: {why}", commit.short());
        return hold(p, c, purpose.clone(), AskKind::Checks, &words);
    }
    if let Err(why) = unchanged(&run, &commit, &tree) {
        return hold(p, c, purpose.clone(), AskKind::Error, &format!("its run's result is discarded: {why}"));
    }
    let report = run.checks.as_ref().and_then(|r| r.report.as_ref());
    let flags = test_changes(report);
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
    let mut c = c;
    if let (true, Some(code)) = (run.ran, run.exit.filter(|e| *e != 0)) {
        let unwalled = matches!(purpose, Purpose::TrainRun { unwalled: true, .. });
        let suite = failed_suite(p, &c, unwalled, ctx);
        // Its log's copies, for each delivery of its news to name.
        c.news = (!run.logs.is_empty()).then(|| SuiteNews { logs: run.logs.clone() });
        failures.push(format!("{suite} failed (exit {code}):\n{}", run.output));
        if run.ran && matches!(purpose, Purpose::TrainRun { test: Some(_), .. }) {
            suite_result(p, &c, &k, false, unwalled);
        }
        k.failing = run.failing.clone().unwrap_or_default();
    }
    let project = c.project.clone();
    let what = if k.queue { "The merge queue's run of its candidate" } else { "The run of its candidate" };
    let failure = Some(format!("{what} {commit} (its head merged onto {}) failed.\n\n{}", k.on, failures.join("\n\n")));
    match (failures.is_empty(), purpose) {
        // Its checks passed: its review round and its suite are next, side by side (fac-375).
        (true, Purpose::TrainRun { on, test: None, .. }) if !k.checked => {
            checked(p, c, k, on, flags, ctx);
        }
        // An entry's checks found something: its round weighs what they say, or the operator's approval (fac-356).
        (false, Purpose::TrainRun { on, test: None, .. }) if !k.checked && crate::reviews::gate::entry(&c) => {
            c.checks_output = Some(failures.join("\n\n"));
            checked(p, c, k, on, flags, ctx);
        }
        (true, _) => suite_passed(p, c, k, purpose, &run, ctx),
        (false, _) => tested(p, c, k, failure, ctx),
    }
    maintain(p, project.as_str(), ctx);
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
        None if k.failure.is_none() => {
            let gated = crate::lifecycle::plat::gated(&c, &k.contents, ctx.config);
            let declined = gate::declined(p, &c, &k.on, &gated);
            if k.queue || !gate::reviewed(&c) || gate::approves(p, &c, &gated) || declined {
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

// FAC-9's pass, by project, tree and the suite's command it ran (4.9.6, M4.11).
fn remember(p: &mut Poster<'_>, c: &Card, tree: &str, command: Vec<String>) {
    let known = p.state.passes.iter().any(|x| x.project == c.project && x.tree == tree && x.command == command)
        || p.other.iter().any(
            |ch| matches!(ch, Change::AddPass(x) if x.project == c.project && x.tree == tree && x.command == command),
        );
    if !known {
        p.other.push(Change::AddPass(Pass { project: c.project.clone(), tree: tree.to_owned(), command }));
    }
}

// The suite's last lines, joined, for a red ask.
fn tail(output: &str) -> String {
    let last: Vec<&str> = output.lines().rev().take(5).collect();
    last.into_iter().rev().collect::<Vec<_>>().join(" / ")
}

// Why a run's suite couldn't run, when it couldn't: a runtime missing, a signal, or an exit the
// project calls its infrastructure's, which is no defect of the code (decision 14).
fn infra(project: &str, run: &FinalRun, ctx: Ctx<'_>) -> Option<String> {
    let listed = ctx.config.projects.get(project).map(|x| x.infra_exits.as_slice()).unwrap_or_default();
    match (run.ran, run.exit) {
        (false, _) | (true, Some(0)) => None,
        (true, Some(126 | 127) | None) => {
            let exit = run.exit.map_or("a signal ended it".to_owned(), |e| format!("exit {e}"));
            Some(format!("the suite couldn't run ({exit}): {}", tail(&run.output)))
        }
        (true, Some(code)) if u8::try_from(code).is_ok_and(|e| listed.contains(&e)) => {
            Some(format!("the suite's infrastructure failed (exit {code}): {}", tail(&run.output)))
        }
        (true, Some(_)) => None,
    }
}

// The commit and the tracked files were the candidate's before the run, and still are after.
fn unchanged(run: &FinalRun, head: &Sha, tree: &str) -> Result<(), String> {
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

// What a pass of Mork's own suite is remembered under beside its command: its wall tests
// passed outside the wall too. A pass remembered without it proves none of them (fac-65).
const WALLS: &str = "its wall tests, outside every wall (fac-65)";

// An outside review's walled pass, remembered apart: it never stands for a pass of both phases (fac-847).
const WALLED_ONLY: &str = "its walled phase alone, its wall tests skipped outside every wall (fac-847)";

pub(crate) fn verification_gates(c: &Card, ctx: Ctx<'_>) -> &'static str {
    if configured_suite(c, ctx.config).is_some() { "review round and suite" } else { "review round" }
}

// Whether a project's suite has wall tests that need a run outside every wall: Mork's own
// project's, whose walled jobs can start no wall inside them (fac-65).
fn walls_owed(project: &str, ctx: Ctx<'_>) -> bool {
    ctx.config.mork.project.as_ref().is_some_and(|own| own.as_str() == project)
}

/// Whether a card is an outside review's entry, a colleague's PR or any branch's: its suite never runs outside
/// every wall (fac-847).
pub fn outside_review(state: &State, c: &Card) -> bool {
    gate::entry(c) && gate::kind(state, c) == ReviewKind::Outside
}

// Whether a card's suite runs its walled phase alone: an outside review's, on Mork's own project (fac-847).
fn walled_only_for(state: &State, c: &Card, ctx: Ctx<'_>) -> bool {
    walls_owed(c.project.as_str(), ctx) && outside_review(state, c)
}
