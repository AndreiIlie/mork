// The messages delivered into a turn, settled with it: read by its accepted reply, or given back to its agent's news.

use mork_types::JobId;
use mork_types::state::{Agent, Job, Owed, Settlement};

use super::JobEnd;
use crate::post::Poster;
use crate::state::{Change, State};

// A refused reply's receipts stay provisional until its correction applies: cancelling that correction must
// never leave a message read in the chat after its news got it back (fac-406).
pub(super) fn settle_read(p: &mut Poster<'_>, a: &Agent, mut job: Job, how: Settlement) -> Change {
    if let Some(of) = &job.corrects
        && owed_correction(a).as_ref() != Some(of)
        && let Some(refused) = p.state.jobs.get(of).filter(|j| j.read.is_some())
    {
        let mut j = refused.clone();
        j.read = Some(j.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect());
        p.other.push(Change::PutJob(Box::new(j)));
    }
    job.read = Some(if owed_correction(a).as_ref() == Some(&job.id) {
        Vec::new()
    } else {
        job.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect()
    });
    super::settle(&job, how, p.now)
}

// The messages delivered into a turn that its finished reply read (fac-389): known before the reply applies, so
// what it decides counts them as read.
pub(super) fn took(a: &mut Agent, job: &Job, end: &JobEnd) {
    let JobEnd::Finished { reply: Ok(_), session, .. } = end else { return };
    a.taken.extend(job.delivered.iter().filter(|s| session.taken.contains(s)));
}

// Unless its reply applied, none was; one not read wakes its agent, whose news says the turn may have read it.
pub(super) fn missed(state: &State, a: &mut Agent, job: &Job, how: &Settlement) -> bool {
    if *how != Settlement::Applied {
        a.taken.retain(|s| !job.delivered.contains(s));
        if let Some(of) = job.corrects.as_ref().filter(|of| owed_correction(a).as_ref() != Some(*of)) {
            give_back(state, a, of);
        }
    }
    let stale =
        |seq: &u64| state.messages_in(&a.place).any(|m| m.seq == *seq && crate::reviews::retire::stale(state, m));
    let missed: Vec<u64> = job.delivered.iter().filter(|s| !a.taken.contains(s) && !stale(s)).copied().collect();
    if missed.is_empty() {
        return false;
    }
    a.missed.extend(&missed);
    // Its wake is no longer only reports, a completion or the build request, which a verdict or a step drops.
    a.report_round = None;
    a.completion_wake = false;
    a.build_wake = false;
    true
}

// A refused reply's turn read what it took, which stays taken only while a correction of it is owed: one that won't
// run gives it back to its agent's news, as a message its session may have read (fac-389).
pub(crate) fn give_back(state: &State, a: &mut Agent, of: &JobId) -> bool {
    let Some(refused) = state.jobs.get(of) else { return false };
    let back: Vec<u64> = refused.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect();
    a.taken.retain(|s| !back.contains(s));
    a.missed.extend(&back);
    !back.is_empty()
}

pub(crate) fn owed_correction(a: &Agent) -> Option<JobId> {
    match &a.owed {
        Some(
            Owed::Correction { of, .. }
            | Owed::Retry { corrects: Some(of), .. }
            | Owed::Continue { corrects: Some(of), .. },
        ) => Some(of.clone()),
        _ => None,
    }
}
