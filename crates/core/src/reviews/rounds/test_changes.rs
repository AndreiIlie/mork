use std::{collections::BTreeMap, fmt::Write as _};

use mork_types::card::Card;
use mork_types::review::test_changes::TestChanges;
use mork_types::review::{Round, Verdict};

/// Writes the test flags or points to the earlier request that listed the same edits.
pub(super) fn write(out: &mut String, rc: &Card, round: &Round) {
    let mut previous = rc.review.iter().flat_map(|review| {
        review.current().rev().filter(|r| r.n < round.n && matches!(r.verdict, Some(Verdict::Passed | Verdict::Failed)))
    });
    let changes = &round.test_changes;
    let last = previous.next();
    if let Some(first) = last
        .into_iter()
        .chain(previous)
        .take_while(|r| r.asked.is_some() && same_test_edits(changes, &r.test_changes))
        .last()
    {
        let _ = write!(
            out,
            "\n\nThe keyed test edits are unchanged. See the round {} request for the full list and verify each reused justification covers the same edit.\n\n",
            first.n
        );
        return;
    }
    list_test_changes(out, changes, last);
}

fn same_test_edits(a: &TestChanges, b: &TestChanges) -> bool {
    if a.keys.is_empty()
        || a.keys.len() != a.flags.len()
        || b.keys.len() != b.flags.len()
        || a.keys.iter().any(String::is_empty)
    {
        return false;
    }
    let mut a: Vec<_> = a.keys.iter().collect();
    let mut b: Vec<_> = b.keys.iter().collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

fn list_test_changes(out: &mut String, changes: &TestChanges, previous: Option<&Round>) {
    let mut remaining = BTreeMap::new();
    for key in previous.into_iter().flat_map(|r| &r.test_changes.keys).filter(|key| !key.is_empty()) {
        *remaining.entry(key).or_insert(0usize) += 1;
    }
    let mut carried = Vec::new();
    let mut required = Vec::new();
    for (i, flag) in changes.flags.iter().enumerate() {
        let count = changes.keys.get(i).and_then(|key| remaining.get_mut(key));
        if let Some(count) = count.filter(|n| **n > 0) {
            *count -= 1;
            carried.push(flag);
        } else {
            required.push(flag);
        }
    }
    for (flags, heading) in [
        (required, "Existing test changes requiring written justification. Give these to the correctness reviewer:"),
        (
            carried,
            "Carried test edits. Reuse an earlier correctness justification that covers the same unchanged edit. Give any remaining flags to the correctness reviewer:",
        ),
    ] {
        if !flags.is_empty() {
            let _ = write!(out, "\n\n{heading}");
            for flag in flags {
                let _ = write!(out, "\n- {flag}");
            }
        }
    }
    if !changes.flags.is_empty() {
        out.push_str("\n\n");
    }
}
