//! The `stance` command (fac-794): the operator's word on how routing and auto passes weigh one quota pool.

use mork_types::Command;
use mork_types::state::Sender;
use mork_types::usage::{Held, Stance, short_name};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::state::{Change, State};

/// `stance` past the buzz: the operator's or an orchestrator's alone, with `pool` already the engine's key for it.
pub fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Stance { pool, stance, until_reset } = cmd else {
        return Decision::refused(format!("`{}` isn't a stance command", cmd.name()));
    };
    if !matches!(from, Sender::Operator | Sender::Orchestrator(_)) {
        return Decision::refused("`stance` is the operator's or an orchestrator's, never a seat's");
    }
    let stance = match stance.trim() {
        "normal" => None,
        "burn" => Some(Stance::Burn),
        "save" => Some(Stance::Save),
        "skip" => Some(Stance::Skip),
        other => return Decision::invalid(format!("`{other}` is no stance: burn, normal, save or skip")),
    };
    let until_ms = if until_reset.unwrap_or(false) {
        match weekly_reset(state, pool, ctx.now) {
            Some(reset) => Some(reset),
            None => {
                return Decision::refused(format!(
                    "no weekly reset is known for `{pool}`, so a stance can't end there"
                ));
            }
        }
    } else {
        None
    };
    let mut d = Decision::ok(json!({"stance": {"pool": pool, "stance": stance, "until_ms": until_ms}}));
    d.changes.push(match stance {
        Some(stance) => Change::PutStance(Held { pool: pool.clone(), stance, until_ms }),
        None => Change::RemoveStance { pool: pool.clone() },
    });
    d.journal("stance", None, json!({"pool": pool, "stance": stance, "until_ms": until_ms, "from": from}));
    d
}

// The pool's own weekly window, the one Usage shows: a reset already past would end the stance as it is set.
fn weekly_reset(state: &State, pool: &str, now: i64) -> Option<i64> {
    let own = |bucket: &str| bucket == "account" || bucket == mork_types::config::AGY_3P_BUCKET;
    state
        .limits
        .values()
        .filter(|l| l.pool_key() == pool && own(&l.bucket) && short_name(&l.window) == "week")
        .filter_map(|l| l.reset_ms())
        .filter(|reset| *reset > now)
        .min()
}
