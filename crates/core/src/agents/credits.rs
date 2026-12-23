use mork_types::config::Cli;
use mork_types::cost::Selection;
use mork_types::state::{Agent, Job};

use crate::decide::{Ctx, JobEnd};
use crate::post::Poster;
use crate::state::{Change, CreditClosure, State};

pub(super) fn blocked(state: &State, ctx: Ctx<'_>, account: &str, model: &str) -> bool {
    ctx.config.claude_pool(account).is_some_and(|p| !p.allows_model(model))
        || active(state, ctx, account, model).is_some()
}

fn active<'a>(state: &'a State, ctx: Ctx<'_>, account: &str, model: &str) -> Option<&'a CreditClosure> {
    state.credit_closures.get(account)?.get(model).filter(|closure| {
        closure.reset_ms.is_none_or(|reset| ctx.now < reset) && closure.stamp.as_deref() == stamp(ctx, account)
    })
}

fn stamp<'a>(ctx: Ctx<'a>, account: &str) -> Option<&'a str> {
    ctx.claude_accounts.get(account).and_then(|s| s.stamp.as_deref())
}

// Held reports can wake the parent in the same decision that closes a child's pair.
pub(super) fn blocks_next_turn(p: &Poster<'_>, a: &Agent) -> bool {
    p.other.iter().any(|change| {
        let Change::PutCreditClosure { account, model, .. } = change else { return false };
        super::models::turn_pair(p.state, a, p.ctx)
            .is_some_and(|c| c.cli == Cli::Claude && c.account.as_ref() == Some(account) && c.model == *model)
    })
}

pub(super) fn rejected(state: &State, job: &Job, end: &JobEnd, ctx: Ctx<'_>) -> Option<Change> {
    if job.stop_requested {
        return None;
    }
    let (JobEnd::Finished { session, .. } | JobEnd::Cut { session, .. }) = end else { return None };
    let reset_ms = session.credit_rejected?.map(|seconds| seconds.saturating_mul(1000));
    let account = job.account.as_ref()?;
    let Selection { cli: Cli::Claude, model, .. } = Selection::from_argv(&job.spec.argv)? else { return None };
    if job.auth_stamp.as_deref() != stamp(ctx, account) || reset_ms.is_some_and(|reset| reset <= ctx.now) {
        return None;
    }
    // Another in-flight turn can report the same rejection without the reset.
    let reset_ms = reset_ms.or_else(|| active(state, ctx, account, &model).and_then(|c| c.reset_ms));
    let closure = CreditClosure { stamp: job.auth_stamp.clone(), reset_ms };
    Some(Change::PutCreditClosure { account: account.clone(), model, closure })
}
