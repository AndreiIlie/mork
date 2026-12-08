use super::*;
use crate::lifecycle::fixes::ordinal;

// What holds a round red: a delegated or self-sustained card's stalemate (its prior round and repeated findings) or a
// loop not converging. Its ask is given on a self-sustained card alone.
pub(super) enum Flag {
    Stalemate(u32, BTreeSet<u32>),
    NotConverging(u32),
}

// A stalemate flags a delegated or self-sustained card's round alone: an Off card's every failed round is held already.
// A loop not converging flags any card's (fac-694, fac-877).
pub(super) fn flag(rc: &Card, held: &PendingTriage, delegated: bool) -> Option<Flag> {
    let stalled = delegated.then(|| stalemate_prev(rc, held)).flatten();
    let stalled = stalled.map(|(prev, repeated)| Flag::Stalemate(prev, repeated));
    stalled.or_else(|| not_converging(rc, held).map(Flag::NotConverging))
}

// Marks and journals the round's flag, and gives the ask's headline and what follows "Review round <n>" in its words.
pub(super) fn mark(
    p: &mut Poster<'_>,
    id: &CardId,
    rc: &Card,
    pending: &mut PendingTriage,
    flag: Option<Flag>,
) -> (String, String) {
    let count = pending.items.len();
    let round = pending.round;
    match flag {
        Some(Flag::Stalemate(prev, repeated)) => {
            let data = json!({"review": rc.id, "round": round, "findings": repeated});
            p.journal("review.stalemate", Some(id.as_str()), data);
            pending.stalemate = true;
            (
                "review stalemate waits for triage".to_owned(),
                format!("stalled: {}", stalemate_summary(prev, repeated.len(), count)),
            )
        }
        Some(Flag::NotConverging(failed)) => {
            let data = json!({"review": rc.id, "round": round, "failed": failed});
            p.journal("review.not_converging", Some(id.as_str()), data);
            pending.not_converging = true;
            (
                format!("review loop not converging: {} failed round in a row waits for triage", ordinal(failed)),
                format!("failed: {}", not_converging_summary(failed, count)),
            )
        }
        None => {
            let word = if count == 1 { "finding waits" } else { "findings wait" };
            ("findings wait for triage".to_owned(), format!("failed: {count} {word} for triage."))
        }
    }
}

// Two consecutive completed rounds under the current plan stall when none of the prior round's
// findings were resolved and every one repeats unresolved in the new round (fac-694).
fn stalemate_prev(rc: &Card, pending: &PendingTriage) -> Option<(u32, BTreeSet<u32>)> {
    let review = rc.review.as_deref()?;
    let prev = review
        .current()
        .rev()
        .find(|r| r.n < pending.round && matches!(r.verdict, Some(Verdict::Passed | Verdict::Failed)))?;
    let prev_set: BTreeSet<u32> = prev.named.iter().copied().collect();
    if prev.verdict != Some(Verdict::Failed) || prev_set.is_empty() {
        return None;
    }
    let resolved = resolved_of(rc);
    if prev_set.iter().any(|n| resolved.contains(n)) {
        return None;
    }
    let curr_open: BTreeSet<u32> = pending.items.iter().map(|i| i.n).filter(|n| !resolved.contains(n)).collect();
    (!curr_open.is_empty() && prev_set.is_subset(&curr_open)).then_some((prev.n, prev_set))
}

fn stalemate_summary(prev: u32, repeated: usize, total: usize) -> String {
    let word = if repeated == 1 { "finding" } else { "findings" };
    if total > repeated {
        format!("{repeated} unresolved {word} repeated from round {prev} ({total} for triage).")
    } else {
        format!("{repeated} unresolved {word} repeated from round {prev}.")
    }
}

// Rounds failing in a row from which a review loop is flagged as not converging (fac-877).
const NOT_CONVERGING: u32 = 6;

// The held round is the 6th or later failed one in a row among the plan in force's completed rounds (fac-877).
fn not_converging(rc: &Card, pending: &PendingTriage) -> Option<u32> {
    let review = rc.review.as_deref()?;
    let before = review
        .current()
        .rev()
        .filter(|r| r.n < pending.round && matches!(r.verdict, Some(Verdict::Passed | Verdict::Failed)))
        .take_while(|r| r.verdict == Some(Verdict::Failed))
        .count();
    let failed = u32::try_from(before).ok()?.saturating_add(1);
    (failed >= NOT_CONVERGING).then_some(failed)
}

fn not_converging_summary(failed: u32, total: usize) -> String {
    let word = if total == 1 { "finding waits" } else { "findings wait" };
    format!("{failed} failed rounds in a row since its plan's approval, not converging; {total} {word} for triage.")
}
