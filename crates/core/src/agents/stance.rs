//! The `stance` command (fac-794): the operator's word on how quota pools are treated.

use mork_types::Command;
use mork_types::state::Sender;
use mork_types::usage::{Held, Stance, short_name};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::state::{Change, State};

/// `stance` past the buzz, which keeps it to the operator and the orchestrators, with `pool` already the engine's
/// key for it.
pub fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Stance { pool, stance, until_reset } = cmd else {
        return Decision::refused(format!("`{}` isn't a stance command", cmd.name()));
    };
    let stance = match stance.trim() {
        "normal" => None,
        "burn" => Some(Stance::Burn),
        "save" => Some(Stance::Save),
        "skip" => Some(Stance::Skip),
        other => return Decision::invalid(format!("`{other}` is no stance: burn, normal, save or skip")),
    };
    // Normal clears the stance, so there is no end to set and no reset it needs.
    let until_ms = if stance.is_some() && until_reset.unwrap_or(false) {
        let Some(reset) = weekly_reset(state, pool, ctx.now) else {
            let period = if pool == "vibe" { "monthly" } else { "weekly" };
            return Decision::refused(format!("no {period} reset is known for `{pool}`, so a stance can't end there"));
        };
        Some(reset)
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

/// The weekly reset ahead of `now` on the pool under key `pool`, where `--until-reset` ends a stance. A window counts
/// with or without a usage reading, and Usage offers the flag from this same answer.
pub fn weekly_reset(state: &State, pool: &str, now: i64) -> Option<i64> {
    let own = |bucket: &str| bucket == "account" || bucket == mork_types::config::AGY_3P_BUCKET;
    let reported = state
        .limits
        .values()
        .filter(|l| {
            let period = short_name(&l.window);
            l.pool_key() == pool
                && own(&l.bucket)
                && (period == "week" || (l.cli == mork_types::config::Cli::Vibe && period == "month"))
        })
        .filter_map(|l| l.reset_ms())
        .filter(|reset| *reset > now)
        .min();
    super::resets::effective(reported, super::resets::predicted(state, pool, now), now)
}
