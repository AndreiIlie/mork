//! An agy turn in a container runs on access that ends, without what renews it (fac-1046): its session goes on in
//! another turn on new access, or waits for `resume`.

use mork_types::JobId;
use mork_types::ask::{AskKind, Color};
use mork_types::state::{Agent, AgentStatus, Job, LoginAccount, Owed, Settlement};
use serde_json::json;

use crate::messages::asks::{Raise, raise};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::state::State;

/// A turn's access ended at the time it was handed for, by agy's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expired {
    /// Whose access it was.
    pub account: LoginAccount,
    /// The turn completed an answer of its model's or a tool call before.
    pub progressed: bool,
}

/// All that the next turn is asked: its session holds the request and what was done of it.
pub(super) const GO_ON: &str = "The access your turn ran on ended before your reply, and this turn runs on new access. Your conversation up to there is complete: go on from where you stopped, towards the reply its last request asks for. A command that finished stays finished: don't run it again. One that ran in the background may have finished or ended meanwhile: look before you start it again, above all when it acts outside your clone.";

const WORDS: &str = "agy's access ended during the turn";

/// Owes the turn that goes on. A turn that had itself gone on, and did nothing before its access ended too, waits
/// for `resume`: without that, access that never lasts would start turn after turn.
pub(super) fn ended(p: &mut Poster<'_>, a: &mut Agent, job: &Job, seen: &Expired) -> Settlement {
    let stalled = job.after_expiry && !seen.progressed;
    let place = card_of(p.state, &a.place).map_or_else(|| a.place.to_string(), |c| c.to_string());
    let data = json!({"job": job.id, "agent": a.key, "held": stalled});
    p.journal("turn.expired", Some(place.as_str()), data);
    let (account, corrects) = (Some(seen.account.clone()), job.corrects.clone());
    a.owed = Some(Owed::Continue { of: job.id.clone(), account, corrects });
    (a.status, a.not_before) = (AgentStatus::Idle, None);
    if stalled {
        (a.paused, a.status) = (true, AgentStatus::Error { words: WORDS.into() });
        let text = format!(
            "{}'s access ended again before the turn that went on had done anything. {}",
            a.key,
            resume_words(a)
        );
        let mut r = Raise::new(&place, AskKind::Error, Color::Red, text);
        r.agent = Some(a.key.clone());
        raise(p, r);
    }
    Settlement::Failed { words: WORDS.into() }
}

pub(crate) fn resume_words(a: &Agent) -> String {
    format!("`resume --agent {}` goes on with its saved conversation, on the login that this host has then.", a.key)
}

/// The turn that an owed one goes on with.
pub(super) fn of<'s>(state: &'s State, a: &Agent) -> Option<&'s Job> {
    let Some(Owed::Continue { of, .. }) = &a.owed else { return None };
    state.jobs.get(of)
}

/// The turn that the seat's next one goes on with, and the account it may go on under, if that is still to be shown.
pub fn goes_on(a: &Agent) -> Option<(&JobId, Option<&LoginAccount>)> {
    let Some(Owed::Continue { of, account, .. }) = &a.owed else { return None };
    Some((of, account.as_ref()))
}

/// `resume --agent` has it go on under whatever account the login is of then.
pub(super) fn released(a: &mut Agent) {
    if let Some(Owed::Continue { account, .. }) = &mut a.owed {
        *account = None;
    }
}
