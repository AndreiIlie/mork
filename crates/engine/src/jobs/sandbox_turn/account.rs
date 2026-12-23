// The account the sandbox's Claude is signed in to, compared before each task with the one the turn was given.

use std::time::Duration;

use serde_json::json;

use super::api::Start;
use super::link::{Link, Said};
use super::{End, FIRST_WAIT, Turn};
use crate::cli::limits::claude_account;
use crate::{claude_accounts, clock, random};

const INIT: Duration = Duration::from_secs(90);
// How often it may fail while Docker answers and shows the sandbox up.
const TRIES: u32 = 3;

/// Refuses the turn unless Claude, asked afresh, shows the picked account. No account's ID is ever told.
pub(super) fn check(turn: &mut Turn) -> Result<(), End> {
    let pool = turn.sandbox.account.clone();
    let logins = crate::paths::Home::new(&turn.home).logins();
    let wanted = claude_accounts::identity(&logins, &pool)
        .ok_or_else(|| End::Failed(format!("Claude account `{pool}` has no usable sign-in on this host")))?;
    let mut wait = FIRST_WAIT;
    let mut failed = 0;
    let found = loop {
        turn.standing()?;
        match asked_afresh(turn) {
            Ok(found) => break found,
            Err(why) => {
                failed += 1;
                turn.lost_touch(&why)?;
                if failed == TRIES {
                    return Err(End::Failed(format!("the sandbox's Claude account couldn't be checked: {why}")));
                }
            }
        }
        turn.pause(&mut wait)?;
    };
    turn.in_touch()?;
    match found {
        Some(id) if id == wanted => Ok(()),
        Some(_) => Err(End::Failed(format!(
            "Claude in the sandbox is signed in to another account than `{pool}`, which this turn was given, so the \
             task wasn't sent: sign Docker Sandboxes in to that account, or pick the other one for this builder"
        ))),
        None => Err(End::Failed(format!(
            "Claude in the sandbox doesn't show which account it is signed in to, so the task wasn't sent: sign Docker \
             Sandboxes in to `{pool}`'s account"
        ))),
    }
}

// The entry an earlier sign-in left is removed first, so only this start of Claude can have written what is read.
fn asked_afresh(turn: &Turn) -> Result<Option<String>, String> {
    let (sbx, name) = (turn.sbx(), turn.vm.name.as_str());
    let mut config = sbx.claude_config(name)?;
    let entry = config.as_object_mut().ok_or("Claude's configuration in the sandbox is no object")?;
    if entry.remove("oauthAccount").is_some() {
        sbx.put_claude_config(name, &config)?;
    }
    initialise(turn)?;
    Ok(claude_account(&sbx.claude_config(name)?).map(|a| a.id))
}

// Claude reads its account as it initialises: the one request it gets asks for nothing else.
fn initialise(turn: &Turn) -> Result<(), String> {
    let words = ["/bin/sh", "-c", super::CLAUDE, "claude", "claude", "-p", "--input-format", "stream-json"];
    let argv: Vec<String> =
        words.into_iter().chain(["--output-format", "stream-json", "--verbose"]).map(str::to_owned).collect();
    let label = format!("account-{}", random::uuid().map_err(|e| e.to_string())?);
    let start = Start { argv: &argv, env: json!(turn.sandbox.env), cwd: &turn.spec.cwd, label: &label };
    let process = turn.api.start(&start, false).map_err(|t| t.words().to_owned())?;
    let done = initialised(turn, &process);
    if done.is_err() {
        let _ = turn.api.signal(&process, "kill");
    }
    done
}

fn initialised(turn: &Turn, process: &str) -> Result<(), String> {
    let mut link = Link::open(&turn.api, process, 0).map_err(|t| t.words().to_owned())?;
    let ask = json!({"type": "control_request", "request_id": "mork-account", "request": {"subtype": "initialize"}});
    link.line(&ask.to_string()).and_then(|()| link.close_input()).map_err(|e| e.to_string())?;
    let since = clock::instant();
    while clock::elapsed(since) < INIT && !turn.end_asked() {
        match link.next(Duration::from_millis(100)) {
            Said::Exited(0) => return Ok(()),
            Said::Exited(code) => return Err(format!("Claude ended with {code} as it was asked for its account")),
            Said::Dropped(why) => return Err(why),
            Said::Behind(_) => return Err("Docker lost what Claude said of its account".into()),
            Said::Chunk { .. } | Said::Nothing => {}
        }
    }
    Err("Claude didn't end within 90 s of being asked for its account".into())
}
