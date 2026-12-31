//! The work of a sandbox's builder on the host: the card's clone made at each commit taken from it, a base that moved
//! past what it holds, and the builder's last turn before it goes.

use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, Stage};
use mork_types::sandbox::{Phase, Sandbox};
use mork_types::state::{Agent, Settlement};
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};

use super::{current, of_seat, put};
use crate::agents::closing;
use crate::decide::{Ctx, Intent};
use crate::messages::asks::{self, Raise};
use crate::post::Poster;
use crate::queue::refresh::{cloning, pending};
use crate::state::{Change, State};

/// A head was taken from the sandbox: the card's clone is made again at it, in place of any older one still owed.
pub(crate) fn taken(p: &mut Poster<'_>, card: &Card) {
    if !current(p, &card.id).is_some_and(|s| s.phase == Phase::Live) {
        return;
    }
    let stale = |w: &Purpose| matches!(w, Purpose::Clone { card: c, at, .. } if *c == card.id && card.head.as_ref() != Some(at));
    let owed: Vec<String> = p.state.owed_work.iter().filter(|(_, w)| stale(w)).map(|(k, _)| k.clone()).collect();
    for key in owed {
        p.other.push(Change::RemoveOwedWork { key });
    }
    follow(p, card);
}

// Has the clone made at the card's head unless it stands there or that is under way; a stopped card's `resume` does.
fn follow(p: &mut Poster<'_>, card: &Card) {
    if card.paused {
        return;
    }
    let (Some(s), Some(at), Some(branch)) = (current(p, &card.id), card.head.clone(), card.branch.clone()) else {
        return;
    };
    let same = |w: &Purpose| matches!(w, Purpose::Clone { card: c, at: a, .. } if *c == card.id && *a == at);
    if s.clone.as_ref() != Some(&at) && !pending(p, same) {
        p.intent(Intent::StartJob { purpose: Purpose::Clone { card: card.id.clone(), at, branch } });
    }
}

/// Whether `work` is a sandboxed card's clone past its start, which a resume makes anew whole.
pub(crate) fn remade(p: &Poster<'_>, card: &Card, work: &Purpose) -> bool {
    card.stage != Stage::Starting
        && matches!(work, Purpose::Clone { .. } | Purpose::Install { .. })
        && current(p, &card.id).is_some()
}

/// The card was resumed: a clone that failed or was stopped is made again.
pub(crate) fn resumed(p: &mut Poster<'_>, card: &Card) {
    if card.head.is_some() {
        follow(p, card);
    }
}

/// An install past the card's start didn't end well: its clone serves nobody.
pub(crate) fn uninstalled(p: &mut Poster<'_>, card: &Card) {
    if card.stage != Stage::Starting
        && let Some(s) = current(p, &card.id)
    {
        put(p, Sandbox { clone: None, ..s });
    }
}

/// Whether the checks of the card's head wait for its clone, whose end starts them.
pub(crate) fn awaits_clone(p: &Poster<'_>, card: &Card) -> bool {
    current(p, &card.id).is_some_and(|s| s.clone != card.head || cloning(p, &card.id))
}

/// The clone was made at `at`: the project's install runs in it, or what waited for it goes on.
pub(crate) fn cloned(p: &mut Poster<'_>, card: Card, at: &Sha, ctx: Ctx<'_>) {
    let Some(s) = current(p, &card.id) else { return };
    put(p, Sandbox { clone: Some(at.clone()), ..s });
    let install = ctx.config.projects.get(&card.project).is_some_and(|c| c.install.is_some());
    if install && card.head.as_ref() == Some(at) {
        p.intent(Intent::StartJob { purpose: Purpose::Install { card: card.id, cloned: None } });
    } else {
        ready(p, card, ctx);
    }
}

/// The clone is ready: the checks that waited for it start, or it is made again at a newer head.
pub(crate) fn ready(p: &mut Poster<'_>, card: Card, ctx: Ctx<'_>) {
    let Some(s) = current(p, &card.id) else { return };
    if s.clone != card.head {
        return follow(p, &card);
    }
    if let (Some(at), Some(branch)) = (card.head.clone(), card.branch.clone()) {
        let id = card.id.clone();
        crate::decide::jobs::answered(p, &Purpose::Install { card: id.clone(), cloned: None });
        crate::decide::jobs::answered(p, &Purpose::Clone { card: id, at, branch });
    }
    if card.stage == Stage::Checks && card.gates.checking.is_some() && card.gates.checking == card.head {
        crate::lifecycle::gates::start_checks(p, card, ctx);
    }
}

/// Whether a seat that reads the card's clone waits until it stands at the card's head, installed.
pub(crate) fn remaking(state: &State, id: &CardId) -> bool {
    let of = |w: &Purpose| matches!(w, Purpose::Install { card, .. } if card == id);
    let head = state.cards.get(id).and_then(|c| c.head.as_ref());
    state.sandboxes.get(id).is_some_and(|s| s.clone.as_ref() != head)
        || state.sandboxes.contains_key(id)
            && (state.owed_work.values().any(of)
                || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(of)))
}

/// What becomes of a base tip a sandboxed builder needs.
pub(crate) enum Base {
    /// The sandbox was made with it.
    Held,
    /// Nothing newer enters a sandbox: an ask holds the card.
    Refused,
}

/// Decides on `tip`, the base's or with `pushed` the PR's head, for a card with a sandbox; none for any other, whose
/// clone imports it.
pub(crate) fn base(p: &mut Poster<'_>, card: &Card, tip: &Sha, pushed: bool) -> Option<Base> {
    current(p, &card.id)?;
    if card.base_tip.as_ref() == Some(tip) {
        return Some(Base::Held);
    }
    let refused = format!(
        "{} conflicts with its PR's head {}, and the pilot brings no commit into a sandbox: settle the PR's branch on the \
         forge, or close the card",
        card.id,
        tip.short()
    );
    let text = format!(
        "the base moved to {} after {}'s sandbox was made, and the pilot brings no newer base into a sandbox: close the \
         card and start it again, and its new run goes on from the last captured commit with the new base beside it",
        tip.short(),
        card.id
    );
    let text = if pushed { refused } else { text };
    asks::raise(p, Raise::new(card.id.as_str(), AskKind::Error, Color::Red, text));
    Some(Base::Refused)
}

/// A capture found the sandbox stopped and started it: the builder's next prompt says so.
pub(crate) fn restarted(p: &mut Poster<'_>, card: &CardId) {
    if let Some(s) = current(p, card) {
        put(p, Sandbox { restarted: true, ..s });
    }
}

fn leaving<'a>(state: &'a State, card: &'a CardId) -> impl Iterator<Item = &'a Agent> {
    state.agents.values().filter(move |a| a.retiring.is_some() && of_seat(state, a).is_some_and(|s| s.card == *card))
}

/// Whether an ended card's sandbox is still needed: its last head is being taken, or its builder's closing turn is due.
pub(super) fn busy(state: &State, card: &CardId) -> bool {
    closing::clone_going(state, card.as_str()) || leaving(state, card).next().is_some()
}

/// An ended card's sandbox couldn't be made ready: its builder's closing turn is skipped.
pub(crate) fn unstarted(p: &mut Poster<'_>, card: &CardId) {
    let seats: Vec<Agent> = leaving(p.state, card).cloned().collect();
    for a in seats {
        closing::settled(p, a, &Settlement::Stopped);
    }
}
