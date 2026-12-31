//! A gate round's verdict (fac-95) counts only from a turn given the round's request and asked about its commit; any
//! other is stale. A pass approves the files reviewed; a fail's findings go to the reviewed card's foreman for fixes.

use mork_types::card::{Card, Mode, Stage};
use mork_types::choice::Difficulty;
use mork_types::ids::{CardId, Sha};
use mork_types::reply::{Finding, Outcome, Reply, Role};
use mork_types::review::{Raised, Round, Verdict};
use mork_types::state::Job;
use serde_json::json;

use crate::decide::Ctx;
use crate::messages::places::Who;
use crate::post::Poster;

/// Where a round of a review on the host kept its proofs in the card's clone, numbered as its verdict's findings.
pub fn proofs_round(round: u32) -> String {
    format!(".git/mork/proofs/round-{round}/")
}

/// The review card's foreman's verdict, `review-pass` or `review-fail`.
pub fn verdict(p: &mut Poster<'_>, mut rc: Card, r: &Reply, job: &Job, ctx: Ctx<'_>) {
    let open = rc.review.as_ref().and_then(|x| x.open()).cloned();
    let seen = job.seen;
    let given = |o: &Round| o.asked.is_some_and(|asked| seen.is_some_and(|s| s > asked));
    let Some(open) = open.filter(|o| given(o) && job.head.as_ref() == Some(&o.commit)) else {
        return stale(p, &rc, job);
    };
    if let Some(round) = rc.review.as_mut().filter(|r| r.head_change.is_some()).and_then(|r| r.open_mut()) {
        round.verdict = Some(Verdict::Deferred(Box::new(r.clone())));
        return p.put_card(rc);
    }
    apply_verdict(p, rc, r, &open, ctx);
}

/// Applies a verdict held for the comparison of this round's source head, if one arrived.
pub(super) fn head_ready(p: &mut Poster<'_>, mut rc: Card, ctx: Ctx<'_>) {
    if let Some(round) = rc.review.as_mut().and_then(|r| r.pending_mut())
        && let Some(Verdict::Deferred(reply)) = round.verdict.take()
    {
        let open = round.clone();
        p.put_card(rc.clone());
        return apply_verdict(p, rc, &reply, &open, ctx);
    }
    p.put_card(rc);
}

fn apply_verdict(p: &mut Poster<'_>, mut rc: Card, r: &Reply, open: &Round, ctx: Ctx<'_>) {
    let passed = r.outcome == Outcome::ReviewPass;
    let waiting = rc.review.as_ref().is_some_and(|x| x.open_findings().next().is_some());
    if passed && waiting && !super::gate::entry(&rc) {
        return premature(p, &rc, open);
    }
    let (findings, named) =
        if passed { Default::default() } else { super::registry::accept(&mut rc, open.n, &r.accepted) };
    let fixer = (!passed).then(|| fixer_of(p, &rc)).flatten();
    let said = if findings.is_empty() { format!("{}\n\n{}", r.hand.headline, r.hand.message) } else { String::new() };
    let Some(review) = rc.review.as_deref_mut() else { return };
    let kept = finding_ids(review, &named);
    if let Some(round) = review.open_mut() {
        round.verdict = Some(if passed { Verdict::Passed } else { Verdict::Failed });
        round.named.clone_from(&named);
    }
    if passed {
        review.approved.extend(open.contents());
    }
    let next = review.next.take();
    let found = findings.len();
    rc.findings = findings;
    let id = rc.id.clone();
    p.put_card(rc.clone());
    let data = json!({"named": kept, "n": open.n, "commit": open.commit, "passed": passed, "findings": found});
    p.journal("review.verdict", Some(id.as_str()), data);
    if let Some(card) = &fixer {
        rate_fix(p, card, r);
    }
    let Some(card) = super::gate::subject(p, &rc).filter(|c| c.stage.is_live()) else { return };
    if !passed || super::gate::entry(&rc) {
        return failed(p, &rc, card, open, (next, &said, &named), ctx);
    }
    say_passed(p, &card.id, open);
    // What was asked while it ran is reviewed now, as far as it passed none of it.
    if let Some(n) = next {
        super::gate::ask(p, &card, &n.commit, &n.base, &n.contents(), n.test_changes, ctx);
    }
    // Its verification completes if its suite ended too (fac-375).
    crate::queue::runs::reviewed(p, &card.id, ctx);
    crate::queue::train::maintain(p, card.project.as_str(), ctx);
}

/// Whether `who`'s reply gives review card `rc`'s round its verdict: its room foreman's, never its DM's.
pub(crate) fn gives_verdict(who: &Who, rc: &Card) -> bool {
    who.role == Role::Foreman && !who.key.as_str().ends_with("/dm") && rc.mode == Mode::Review
}

/// The full card whose builder fixes a failed round of `rc`, rated by its `fix_difficulty`; a report card has none.
pub(crate) fn rated_fixer(p: &Poster<'_>, rc: &Card) -> Option<CardId> {
    fixer_of(p, rc).filter(|id| builds(p, id))
}

fn builds(p: &Poster<'_>, card: &CardId) -> bool {
    p.card(card).is_some_and(|c| c.mode == Mode::Full)
}

// The foreman's rating of the builder's fix stays on the fixing card for the fix and join requests that follow.
fn rate_fix(p: &mut Poster<'_>, card: &CardId, r: &Reply) {
    let Some(mut c) = p.card(card).filter(|_| builds(p, card)) else { return };
    c.fix_difficulty = r.fix_difficulty.as_deref().and_then(|w| Difficulty::for_seat("builder", w).ok());
    p.put_card(c);
}

fn say_passed(p: &mut Poster<'_>, id: &CardId, open: &Round) {
    let text = format!(
        "Its review card's round {} passed {} file(s) as commit {} has them.",
        open.n,
        open.files.len(),
        open.commit.short()
    );
    crate::queue::members::say(p, id, &format!("review round {} passed", open.n), &text);
}

fn finding_ids(review: &mork_types::review::Review, named: &[u32]) -> Vec<serde_json::Value> {
    let numbers: std::collections::BTreeSet<_> = named.iter().collect();
    review
        .raised
        .iter()
        .filter(|f| numbers.contains(&f.n))
        .map(|f| json!({"n":f.n,"round":f.round,"by":f.by}))
        .collect()
}

// A failed round's report: an entry's run reports once its
// round and its suite both ended, whatever either's result (fac-375); our card's findings go to its foreman.
fn failed(
    p: &mut Poster<'_>,
    rc: &Card,
    card: Card,
    round: &Round,
    (next, said, named): (Option<Round>, &str, &[u32]),
    ctx: Ctx<'_>,
) {
    if super::gate::entry(rc) {
        if let Some(n) = next {
            super::gate::ask(p, &card, &n.commit, &n.base, &n.contents(), n.test_changes, ctx);
        }
        return crate::queue::runs::reviewed(p, &rc.id, ctx);
    }
    back(p, card, rc, round, (said, named), ctx);
}

/// An open finding takes the words that a later verdict has for it.
pub(super) fn reworded(x: &mut Raised, f: &Finding) {
    (x.file, x.line) = (f.file.clone(), f.line);
    (x.summary, x.proof) = (f.summary.clone(), f.proof.clone());
}

pub(super) fn new_raised(n: u32, round: u32, by: &str, f: &Finding) -> Raised {
    Raised {
        n,
        round,
        by: by.to_owned(),
        file: f.file.clone(),
        line: f.line,
        summary: f.summary.clone(),
        proof: f.proof.clone(),
        action: None,
        comment: None,
        resolved: false,
        declined: false,
        withdrawn: false,
        thread: None,
        thread_error: None,
        answer: None,
        dropped: None,
        dropped_words: None,
    }
}

/// A verdict finding's summary as its comment shows it, without its raiser's tag or its kept number.
pub(super) fn bare_summary(summary: &str) -> &str {
    numbered(raiser(summary).1).1
}

// A finding's number, from a leading `#<n>` naming one still open, and its summary without it.
fn numbered(summary: &str) -> (Option<u32>, &str) {
    let Some(rest) = summary.strip_prefix('#') else { return (None, summary) };
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    match rest[..digits].parse() {
        Ok(n) => (Some(n), rest[digits..].trim_start()),
        Err(_) => (None, summary),
    }
}

// A finding's raiser, from the leading `[reviewer-2]` its foreman tagged it with, and its summary
// without it; untagged, the foreman's own.
fn raiser(summary: &str) -> (&str, &str) {
    let tagged = summary.strip_prefix('[').and_then(|s| s.split_once(']'));
    match tagged.filter(|(n, _)| crate::agents::children::role_of(n) == Some(Role::Reviewer)) {
        Some((name, rest)) => (name, rest.trim_start()),
        None => ("foreman", summary),
    }
}

// The card whose clone fixes a failed round (fac-263): our card's, or our PR's owner; a colleague's PR or branch has no fixer, nor has a card past its life.
fn fixer_of(p: &Poster<'_>, rc: &Card) -> Option<CardId> {
    let live = super::gate::subject(p, rc).is_some_and(|c| c.stage.is_live());
    let fixer = match rc.pr.filter(|_| super::gate::entry(rc)) {
        Some(pr) => crate::queue::approval::owner(p.state, rc.project.as_str(), pr).map(|c| c.id.clone()),
        None => super::gate::subject_of(rc).cloned(),
    };
    fixer.filter(|_| live)
}

// A verdict counts only for an asked round still waiting for its reply.
fn stale(p: &mut Poster<'_>, rc: &Card, job: &Job) {
    let open = rc.review.as_ref().and_then(|x| x.open());
    p.journal("review.stale", Some(rc.id.as_str()), json!({"head": job.head, "open": open.map(|o| o.n)}));
    let waits = match open.filter(|o| o.asked.is_some()) {
        Some(o) => format!("Round {} waits for your verdict on commit {}.", o.n, o.commit.short()),
        None => "No round waits for a verdict now.".to_owned(),
    };
    let pending = rc.review.as_ref().and_then(|r| r.pending()).filter(|r| r.has_verdict());
    let text = if let Some(r) = pending {
        format!("That verdict counts for nothing: round {} already has a verdict awaiting the PR head comparison.", r.n)
    } else {
        format!(
            "That verdict counts for nothing: it isn't about the round under way, or came before its request. {waits}"
        )
    };
    crate::messages::requests::tell_agent(p, &rc.id, Role::Foreman, "verdict not counted", &text);
}

/// The prompt's standing verdict status for a review card.
pub(crate) fn under_way(rc: &Card) -> String {
    if rc.mode != Mode::Review {
        return String::new();
    }
    match rc.review.as_deref().and_then(|r| r.pending()).filter(|o| o.asked.is_some()) {
        Some(o) if o.has_verdict() => {
            format!("\n## The round under way\n\nRound {} has a verdict awaiting the PR head comparison.\n", o.n)
        }
        Some(o) => format!(
            "\n## The round under way\n\nRound {}: commit `{}` against base `{}`, your clone at it. A verdict counts for it alone.\n",
            o.n, o.commit, o.base,
        ),
        None => "\n## The round under way\n\nNone: no round waits for a verdict now.\n".to_owned(),
    }
}

// Our card's pass cannot count while any finding stays open (fac-111).
fn premature(p: &mut Poster<'_>, rc: &Card, round: &Round) {
    let open: Vec<&Raised> = rc.review.iter().flat_map(|r| r.open_findings()).collect();
    let ns: Vec<u32> = open.iter().map(|f| f.n).collect();
    p.journal("review.premature", Some(rc.id.as_str()), json!({"n": round.n, "open": ns}));
    let (ways, own) = if super::gate::branch_gate(rc) {
        (
            ", one a standing decision of the operator's on the card rules out, with `--declined`, or a mistaken finding of its own, with `--dropped '<words>'`",
            "verify, decline or drop",
        )
    } else {
        (
            ", or one a standing decision of the operator's on the card rules out, with `--declined`",
            "verify and resolve",
        )
    };
    let mut text = format!(
        "That pass counts for nothing: round {} can't pass while a finding stays open. Each reviewer verifies its own and resolves each one fixed, `mork ctl resolve {} <n>`{ways}, in a turn of this round; yours you {own} yourself. Then give your verdict again, failing with what stays open:",
        round.n, rc.id
    );
    for f in open {
        text.push_str(&super::findings::open_line(f));
    }
    if rc.pr.is_none() {
        text.push_str(super::rounds::BRANCH_FOREMAN_DROP);
    }
    crate::messages::requests::ask_agent(
        p,
        &rc.id,
        Role::Foreman,
        &format!("round {} waits for its findings", round.n),
        &text,
    );
    super::retire::mark_last(p, round.n);
}

/// The sentence saying the card has moved past the reviewed head, or none while its head is that one.
pub fn moved_on(reviewed: Option<&Sha>, card: &Card) -> String {
    match card.head.as_ref().filter(|h| Some(*h) != reviewed) {
        Some(h) => format!(
            " {}'s current head is {}, at stage {}: check which of these findings that head still has before fixing.",
            card.id,
            h.short(),
            card.stage.as_str()
        ),
        None => String::new(),
    }
}

// A failed round with findings waits for triage when flagged (a stalemate or a loop not converging), else goes
// straight to the builder; one with no findings always does.
fn back(p: &mut Poster<'_>, c: Card, rc: &Card, round: &Round, (said, named): (&str, &[u32]), ctx: Ctx<'_>) {
    if !rc.findings.is_empty() {
        return super::triage::from_verdict(p, c, rc, round, named, ctx);
    }
    let id = c.id.clone();
    let findings = format!("It failed with no findings: {said}");
    // An earlier finding that is still open stays with the builder.
    super::registry::give(p, &rc.id);
    let moved = moved_on(Some(round.head.as_ref().unwrap_or(&round.commit)), &c);
    let text =
        format!("Review round {} of {id} failed, on commit {}.{moved} {findings}", round.n, round.commit.short());
    // Under verification, its suite still ends first and both results go back together (fac-375).
    if crate::queue::runs::hold_round(p, &c, mork_types::landing::HeldRound::Text { text: text.clone() }, ctx) {
        return;
    }
    if c.stage == Stage::Merging && c.landing.is_some() && !crate::queue::order::landing(&c) {
        let why = format!("its review round {} failed", round.n);
        return crate::queue::members::leave(p, c, &why, &text, ctx);
    }
    crate::messages::requests::ask_fix_or_join(p, &id, &format!("Review round {} failed", round.n), &text);
}
