//! A gate round's verdict (fac-95) counts only from a turn given the round's request and asked about its commit; any
//! other is stale. A pass approves the files reviewed; a fail's findings go to the reviewed card's foreman for fixes.

use mork_types::card::{Card, Mode, Stage};
use mork_types::choice::Difficulty;
use mork_types::ids::{CardId, Sha};
use mork_types::reply::{Finding, Outcome, Reply, Role};
use mork_types::review::{Proofs, Raised, Round, Verdict};
use mork_types::state::Job;
use serde_json::json;

use crate::container::rounds;
use crate::decide::{Ctx, Intent};
use crate::messages::places::Who;
use crate::post::Poster;

/// Where a review clone's reviewers save their executable proofs, in its `.git` (fac-263).
pub const PROOFS: &str = ".git/mork/proofs/";

/// Where a round's own proofs are kept in the review clone, numbered as its verdict's findings (fac-377).
pub fn proofs_round(round: u32) -> String {
    format!("{PROOFS}round-{round}/")
}

/// What an executable proof is, told to every seat that writes or reruns one (fac-276).
pub const PROOF_RULE: &str = "An executable proof checks the correct behaviour, so it fails on the buggy commit and passes once the finding is fixed: the same file then verifies the fix, rerun in a later round. It reaches the code through its working folder, never an absolute path to a clone, which a later round replaces. Each round's proofs stay in its own `.git/mork/proofs/round-<n>/` folder through the rounds.";

/// Where a failed round's proofs are copied in the clone of the card that fixes it.
pub fn proofs_copy(round: u32) -> String {
    format!(".git/mork/review-proofs/round-{round}/")
}

#[derive(Default)]
struct RaisedVerdict {
    findings: Vec<Finding>,
    named: Vec<u32>,
    positions: Vec<u32>,
}

impl RaisedVerdict {
    // Stored on `Proofs::Pending` only when compacted duplicates shifted verdict positions away from `Round.named`.
    fn pending_positions(&self) -> Vec<u32> {
        if self.positions == self.named { Vec::new() } else { self.positions.clone() }
    }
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
    let raised = if passed { RaisedVerdict::default() } else { raise(&mut rc, open.n, r) };
    let fixer = (!passed).then(|| fixer_of(p, &rc)).flatten();
    // A failed round's report waits for its proofs' copy to end, and so does the round asked while it ran (fac-377).
    // A container builder gets findings straight from the host; a host fixer still needs them copied into its clone.
    let copies = fixer
        .clone()
        .filter(|id| !rounds::reviews(&rc) || p.card(id).is_some_and(|c| !crate::container::clones::owns(&c)));
    let said =
        if raised.findings.is_empty() { format!("{}\n\n{}", r.hand.headline, r.hand.message) } else { String::new() };
    let Some(review) = rc.review.as_deref_mut() else { return };
    let kept = finding_ids(review, &raised.named);
    if let Some(round) = review.open_mut() {
        let pending = raised.pending_positions();
        round.verdict = Some(if passed { Verdict::Passed } else { Verdict::Failed });
        round.named = raised.named;
        round.proofs = copies.as_ref().map(|_| Proofs::Pending { said: said.clone(), named: pending });
    }
    if passed {
        review.approved.extend(open.contents());
    }
    let next = if copies.is_some() { None } else { review.next.take() };
    rc.findings = raised.findings.clone();
    let id = rc.id.clone();
    p.put_card(rc.clone());
    let data =
        json!({"named": kept, "n": open.n, "commit": open.commit, "passed": passed, "findings": raised.findings.len()});
    p.journal("review.verdict", Some(id.as_str()), data);
    if let Some(card) = &fixer {
        rate_fix(p, card, r);
    }
    if let Some(card) = copies {
        return p.intent(Intent::CopyProofs { review: id, card, round: open.n });
    }
    let Some(card) = super::gate::subject(p, &rc).filter(|c| c.stage.is_live()) else { return };
    if !passed || super::gate::entry(&rc) {
        return failed(p, &rc, card, open, (next, &said, &raised.positions), ctx);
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

// A verdict's report, a failed round's once its proofs' copy ended or none was owed: an entry's run reports once its
// round and its suite both ended, whatever either's result (fac-375); our card's findings go to its foreman.
fn failed(
    p: &mut Poster<'_>,
    rc: &Card,
    card: Card,
    round: &Round,
    (next, said, positions): (Option<Round>, &str, &[u32]),
    ctx: Ctx<'_>,
) {
    if super::gate::entry(rc) {
        if let Some(n) = next {
            super::gate::ask(p, &card, &n.commit, &n.base, &n.contents(), n.test_changes, ctx);
        }
        return crate::queue::runs::reviewed(p, &rc.id, ctx);
    }
    back(p, card, rc, round, (said, positions), ctx);
}

/// The copy of a failed round's proofs ended, `Ok` with the files copied: the round records it, and its
/// failed verdict is reported, as it would have been without the wait (fac-377).
pub fn copied(p: &mut Poster<'_>, id: &CardId, round: u32, result: &Result<u32, String>, ctx: Ctx<'_>) {
    let Some(mut rc) = p.card(id) else { return };
    let Some(review) = rc.review.as_deref_mut() else { return };
    let next = review.next.take();
    let Some(r) = review.rounds.iter_mut().find(|r| r.n == round) else { return };
    let Some(Proofs::Pending { said, named }) = r.proofs.take() else { return };
    r.proofs = Some(match result {
        Ok(0) => Proofs::Empty,
        Ok(files) => Proofs::Copied { files: *files },
        Err(why) => Proofs::Failed { why: why.clone() },
    });
    let r = r.clone();
    p.put_card(rc.clone());
    p.journal("review.proofs", Some(id.as_str()), json!({"n": round, "result": r.proofs}));
    let Some(card) = super::gate::subject(p, &rc).filter(|c| c.stage.is_live()) else { return };
    // `named` is empty when no duplicates compacted `r.named`, so `r.named` holds the round's positions.
    let positions = if named.is_empty() { &r.named } else { &named };
    failed(p, &rc, card, &r, (next, &said, positions), ctx);
}

/// A failed round's proofs whose copy a restart cut short are copied again (fac-377).
pub fn recover(p: &mut Poster<'_>) {
    let cards: Vec<Card> =
        p.state.cards.values().filter(|c| c.mode == Mode::Review && c.stage.is_live()).cloned().collect();
    for rc in cards {
        let pending =
            rc.review.iter().flat_map(|r| &r.rounds).filter(|r| matches!(r.proofs, Some(Proofs::Pending { .. })));
        for round in pending.map(|r| r.n).collect::<Vec<_>>() {
            if let Some(card) = fixer_of(p, &rc) {
                p.intent(Intent::CopyProofs { review: rc.id.clone(), card, round });
            }
        }
    }
}

// A failed round's findings and their numbers, each kept with its raiser, a leading `[reviewer-2]` nothing posts
// (fac-111). One still open, named by its `#<n>`, isn't raised twice: it takes the verdict's words (fac-346).
fn raise(rc: &mut Card, round: u32, r: &Reply) -> RaisedVerdict {
    if rounds::reviews(rc) {
        let (findings, named) = super::registry::accept(rc, round, &r.accepted);
        return RaisedVerdict { findings, positions: named.clone(), named };
    }
    let findings = &r.findings;
    let Some(review) = rc.review.as_deref_mut() else {
        return RaisedVerdict { findings: findings.to_vec(), ..RaisedVerdict::default() };
    };
    let (mut out, mut seen) = (RaisedVerdict::default(), std::collections::BTreeSet::new());
    for f in findings {
        let (by, rest) = raiser(&f.summary);
        let (kept, summary) = numbered(rest);
        let f = Finding { summary: summary.to_owned(), ..f.clone() };
        let (n, first) = raise_one(review, round, (by, kept), &f, &mut seen);
        out.positions.push(n);
        if first {
            out.named.push(n);
            out.findings.push(f);
        }
    }
    out
}

// Each finding number enters a round's verdict at most once while preserving its 1-based position.
fn raise_one(
    review: &mut mork_types::review::Review,
    round: u32,
    (by, kept): (&str, Option<u32>),
    f: &Finding,
    seen: &mut std::collections::BTreeSet<u32>,
) -> (u32, bool) {
    if let Some(x) = kept.and_then(|n| review.raised.iter_mut().find(|x| !x.resolved && x.n == n)) {
        let first = seen.insert(x.n);
        if first {
            reworded(x, f);
        }
        return (x.n, first);
    }
    let same = |x: &Raised| !x.resolved && super::findings::same(x, f);
    if let Some(x) = review.raised.iter_mut().find(|x| same(x)) {
        let first = seen.insert(x.n);
        if first {
            x.proof.clone_from(&f.proof);
        }
        return (x.n, first);
    }
    let max_raised = review.raised.iter().map(|x| x.n).max().unwrap_or_default();
    let max_entry = review.registry.entries.iter().map(|e| e.n).max().unwrap_or_default();
    let n = max_raised.max(max_entry) + 1;
    seen.insert(n);
    review.raised.push(new_raised(n, round, by, f));
    (n, true)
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

// The card whose clone fixes a failed round, and gets its proofs before a next round's clone replaces them
// (fac-263): our card's, or our PR's owner; a colleague's PR or branch has no fixer, nor has a card past its life.
fn fixer_of(p: &Poster<'_>, rc: &Card) -> Option<CardId> {
    let live = super::gate::subject(p, rc).is_some_and(|c| c.stage.is_live());
    let fixer = match rc.pr.filter(|_| super::gate::entry(rc)) {
        Some(pr) => crate::queue::approval::owner(p.state, rc.project.as_str(), pr).map(|c| c.id.clone()),
        None => super::gate::subject_of(rc).cloned(),
    };
    fixer.filter(|_| live)
}

/// The fix request's line saying what became of round `round`'s own proofs, copied into the fixer's clone.
pub fn proofs(rc: &Card, round: &Round) -> String {
    if rounds::reviews(rc) {
        let how =
            round.proofs.as_ref().map_or_else(|| super::registry::TO_FIX.to_owned(), super::registry::copied_to_host);
        return format!("\n\n{how}");
    }
    let to = proofs_copy(round.n);
    let how = match &round.proofs {
        Some(Proofs::Copied { files }) => format!(
            "Its round's executable proofs, {files} file(s), were copied into your clone at `{to}`: a file whose name starts with `<i>-` proves finding <i> of this round, and the folder holds this round's proofs alone. Run one from your clone's root against your fix: it was written to fail on the bug and pass once fixed, and a path in it that names the review clone is for you to repoint."
        ),
        Some(Proofs::Empty) => {
            format!("Its reviewers saved no executable proofs for this round: nothing was copied to `{to}`.")
        }
        Some(Proofs::Failed { why }) => format!(
            "Copying its round's executable proofs to `{to}` failed: {why}. Whether any were saved is unknown, and the folder may be missing or partly copied."
        ),
        Some(Proofs::Pending { .. }) | None => {
            format!("No copy of its round's executable proofs to `{to}` is recorded.")
        }
    };
    format!("\n\n{how}")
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
            "\n## The round under way\n\nRound {}: commit `{}` against base `{}`, {} clone at it. A verdict counts for it alone.\n",
            o.n,
            o.commit,
            o.base,
            if rounds::reviews(rc) { "your" } else { "the card's" }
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
fn back(p: &mut Poster<'_>, c: Card, rc: &Card, round: &Round, (said, positions): (&str, &[u32]), ctx: Ctx<'_>) {
    if !rc.findings.is_empty() {
        return super::triage::from_verdict(p, c, rc, round, positions, ctx);
    }
    let id = c.id.clone();
    let findings = format!("It failed with no findings: {said}");
    // An earlier finding that is still open stays with the builder.
    super::registry::give(p, &rc.id);
    let proofs = if rounds::reviews(rc) { String::new() } else { proofs(rc, round) };
    let moved = moved_on(Some(round.head.as_ref().unwrap_or(&round.commit)), &c);
    let text = format!(
        "Review round {} of {id} failed, on commit {}.{moved} {findings}{proofs}",
        round.n,
        round.commit.short()
    );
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
