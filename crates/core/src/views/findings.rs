use std::collections::{BTreeMap, BTreeSet};

use mork_types::CardId;
use mork_types::card::{Card, Mode};
use mork_types::review::{
    FindingState, FindingView, Raised, Review, ReviewerCounts, Round, RoundView, TriageFindingView, TriageView, Verdict,
};
use serde_json::{Value, json};

use crate::decide::Decision;
use crate::reviews::gate::{id_of, subject_of};
use crate::state::State;

/// A finding's state: a drop outranks a decline, which outranks a plain resolve.
pub(crate) fn state_of(f: &Raised) -> FindingState {
    match (f.is_dropped(), f.declined, f.resolved) {
        (true, ..) => FindingState::Dropped,
        (false, true, _) => FindingState::Declined,
        (false, false, true) => FindingState::Resolved,
        (false, false, false) => FindingState::Open,
    }
}

fn to_view(f: &Raised) -> FindingView {
    FindingView {
        n: f.n,
        round: f.round,
        by: f.by.clone(),
        file: f.file.clone(),
        line: f.line,
        summary: f.summary.clone(),
        state: state_of(f),
        proof: f.proof.clone(),
    }
}

/// Parent card id when `card` is a live internal review card linked to a live parent card (fac-680).
pub(super) fn folded_parent(state: &State, card: &Card) -> Option<CardId> {
    if !card.stage.is_live() {
        return None;
    }
    let of = subject_of(card)?;
    state.cards.get(of).is_some_and(|p| p.stage.is_live()).then(|| of.clone())
}

/// Live folded internal review card of `parent`, if one exists (fac-680).
pub(super) fn folded_review<'a>(state: &'a State, parent: &Card) -> Option<&'a Card> {
    if parent.mode == Mode::Review || !parent.stage.is_live() {
        return None;
    }
    let reviews = |c: &&Card| c.stage.is_live() && subject_of(c) == Some(&parent.id);
    state.cards.get(&id_of(parent)).filter(reviews).or_else(|| state.cards.values().find(reviews))
}

// The card itself when it is a review card, else the one reviewing it, its branch card's id first.
pub(super) fn review_card<'a>(state: &'a State, card: &'a Card) -> Option<(&'a Card, &'a Review)> {
    if let Some(review) = card.review.as_deref() {
        return Some((card, review));
    }
    let reviews = |c: &&Card| subject_of(c) == Some(&card.id);
    let rc = state.cards.get(&id_of(card)).filter(reviews).or_else(|| state.cards.values().find(reviews))?;
    rc.review.as_deref().map(|review| (rc, review))
}

/// The current plan's latest non-superseded round number for `card` or its review card (fac-680).
pub(super) fn current_round(state: &State, card: &Card) -> Option<u32> {
    if let Some(t) = &card.triage {
        return Some(t.round);
    }
    let (_, review) = review_card(state, card)?;
    review.current().rev().find(|r| r.verdict != Some(Verdict::Superseded)).map(|r| r.n)
}

pub(super) fn round_findings<'a>(review: &'a Review, r: &Round) -> Vec<&'a Raised> {
    if !r.named.is_empty() {
        let mut seen = BTreeSet::new();
        r.named
            .iter()
            .copied()
            .filter(|n| seen.insert(*n))
            .filter_map(|n| review.raised.iter().find(|f| f.n == n))
            .collect()
    } else {
        review.raised.iter().filter(|f| f.round == r.n).collect()
    }
}

pub(super) fn round_view(review: &Review, r: &Round) -> RoundView {
    let verdict = match r.verdict {
        Some(Verdict::Passed) => "passed",
        Some(Verdict::Failed) => "failed",
        Some(Verdict::Superseded) => "superseded",
        Some(Verdict::Deferred(_)) => "verdict awaiting PR head comparison",
        None => "under way",
    };
    let findings: Vec<FindingView> = round_findings(review, r).into_iter().map(to_view).collect();
    let reviewers = reviewer_counts(r, &findings);
    RoundView { n: r.n, commit: r.commit.short().to_owned(), verdict: verdict.to_owned(), findings, reviewers }
}

fn reviewer_counts(r: &Round, findings: &[FindingView]) -> BTreeMap<String, ReviewerCounts> {
    let decided = matches!(r.verdict, Some(Verdict::Passed | Verdict::Failed));
    let mut counts: BTreeMap<_, _> = r
        .reviewers
        .iter()
        .map(|(name, report)| {
            (name.clone(), ReviewerCounts { reported: report.findings.len(), kept: decided.then_some(0) })
        })
        .collect();
    if r.verdict == Some(Verdict::Failed) {
        let mut seen = BTreeSet::new();
        for f in findings.iter().filter(|f| seen.insert(f.n)) {
            if let Some(kept) = counts.get_mut(&f.by).and_then(|c| c.kept.as_mut()) {
                *kept += 1;
            }
        }
    }
    counts
}

/// Open failed-round triage data attached to the parent card's room view (fac-680).
pub(super) fn triage_for_card(state: &State, card: &Card) -> Option<TriageView> {
    let t = card.triage.as_ref()?;
    if !state.asks.get(&t.ask).is_some_and(|a| a.open) {
        return None;
    }
    let review = state.cards.get(&t.review)?.review.as_deref()?;
    let mut seen = BTreeSet::new();
    let findings = t
        .items
        .iter()
        .filter(|item| seen.insert(item.n))
        .filter_map(|item| {
            let f = review.raised.iter().find(|x| x.n == item.n)?;
            Some(TriageFindingView {
                n: f.n,
                by: f.by.clone(),
                file: f.file.clone(),
                line: f.line,
                summary: f.summary.clone(),
                proof: f.proof.clone(),
            })
        })
        .collect();
    Some(TriageView { ask: t.ask.clone(), review: t.review.clone(), round: t.round, stalemate: t.stalemate, findings })
}

/// `findings <card>`: its review card's raised findings, oldest first, each with its state; with its proof
/// only when `full` (fac-897).
pub(super) fn findings(state: &State, card: &str, full: bool) -> Decision {
    let Some(asked) = crate::lifecycle::card_exact_or_lowercase(state, card) else {
        return Decision::refused(format!("no card `{card}` in the state"));
    };
    let Some((rc, review)) = review_card(state, asked) else {
        return Decision::ok(json!({"findings": {"card": asked.id, "of": null, "findings": []}}));
    };
    let list: Vec<Value> = review
        .raised
        .iter()
        .map(|f| {
            let mut v = json!({"n": f.n, "round": f.round, "by": f.by, "file": f.file, "line": f.line,
                               "summary": f.summary, "state": state_of(f)});
            if full {
                v["proof"] = json!(f.proof);
            }
            v
        })
        .collect();
    let of = subject_of(rc);
    Decision::ok(json!({"findings": {"card": rc.id.as_str(), "of": of, "findings": list}}))
}
