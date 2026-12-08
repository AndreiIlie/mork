//! What a card's state says of how its run goes: who makes it, whether it is agreeing its specification or may write its
//! clone, its mode's word, and whether its build started with nothing to clarify.

use mork_types::card::{ApprovedVia, Card, Mode, Stage};

/// Whether the card is agreeing its specification: a full card started, or at its brief.
pub fn agreeing(card: &Card) -> bool {
    matches!(card.stage, Stage::Starting | Stage::Brief) && card.mode == Mode::Full
}

/// Whether a full card's outline is approved (fac-964): a deliverable is planned or built from then on, and before it,
/// or back at brief, the card is in Spec.
pub fn outline_approved(card: &Card) -> bool {
    card.approval.is_some()
}

/// Whether a card's agents may write its clone: not a report card's (section 4).
pub fn clone_writable(card: &Card) -> bool {
    card.mode != Mode::Report
}

pub fn mode_word(m: Mode) -> &'static str {
    match m {
        Mode::Full => "full",
        Mode::Light => "light",
        Mode::Report => "report",
        Mode::Review => "review",
    }
}

/// Whether the card's build started with nothing to clarify, on no approval of the operator's (fac-24).
pub fn clear(c: &Card) -> bool {
    c.approval.as_ref().is_some_and(|a| a.via == ApprovedVia::Clear)
}
