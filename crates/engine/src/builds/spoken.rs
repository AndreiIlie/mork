use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::{BuildError, binary};
use crate::jobs::launch;
use crate::paths::Home;

fn unknown(reason: impl std::fmt::Display) -> BuildError {
    BuildError::Bad(format!("the target build's container support couldn't be established: {reason}"))
}

pub(super) fn of_target(home: &Home, full: &str) -> Result<Vec<u32>, BuildError> {
    let bin = binary(home, full);
    let program = bin.to_str().ok_or_else(|| unknown("the target build's path isn't UTF-8"))?;
    let output = launch::short(home.root(), &[program, "version", "--json"], Path::new("."), Duration::from_secs(5))
        .map_err(unknown)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let why = format!("version --json exited {}", output.status);
        return Err(match stderr.trim() {
            "" => unknown(why),
            detail => unknown(format!("{why}: {detail}")),
        });
    }
    parsed(full, &output.stdout)
}

fn parsed(full: &str, stdout: &[u8]) -> Result<Vec<u32>, BuildError> {
    let v: Value =
        serde_json::from_slice(stdout).map_err(|e| unknown(format!("version --json output isn't JSON: {e}")))?;
    if !v.is_object() {
        return Err(unknown("version --json output isn't a JSON object"));
    }
    match v.get("commit").and_then(Value::as_str) {
        Some(got) if got == full => {}
        Some(got) => return Err(unknown(format!("version --json reported commit `{got}`, not {full}"))),
        None => return Err(unknown("version --json reported no commit")),
    }
    match v.get("dirty").and_then(Value::as_bool) {
        Some(false) => {}
        Some(true) => return Err(unknown("version --json reported dirty true")),
        None => return Err(unknown("version --json didn't report dirty as false")),
    }
    let malformed = || unknown("version --json reported malformed mini_protocols");
    match v.get("mini_protocols") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|x| x.as_u64().and_then(|n| u32::try_from(n).ok()))
            .collect::<Option<Vec<u32>>>()
            .ok_or_else(malformed),
        Some(_) => Err(malformed()),
    }
}

/// Refuses startup when a non-discardable container uses a Mini-Mork protocol this build doesn't speak, such as an
/// incompatible build pinned while PR containers were stopped after a later head reopened them before restart.
pub fn check_startup_minis(home: &Home, own: &str, state: &mork_core::state::State) -> Result<(), String> {
    let mut bad: Vec<(u32, String)> = state
        .containers
        .values()
        .filter(|c| !mork_core::container::upgrade_discardable(state, c))
        .filter_map(|c| {
            let proto = c.protocol?;
            (!mork_types::mini::PROTOCOLS.contains(&proto)).then(|| (proto, format!("{} ({})", c.name, c.card)))
        })
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    bad.sort();
    let proto = bad[0].0;
    let names: Vec<&str> = bad.iter().map(|(_, name)| name.as_str()).collect();
    let speakers = mini_speakers(home, own, proto);
    let builds = if speakers.is_empty() { "none here".to_owned() } else { speakers.join(", ") };
    Err(format!(
        "the state still holds live or active container(s) on Mini-Mork protocol {proto}: {}. This build speaks {:?}. \
         Builds that speak protocol {proto}: {builds}. Pin and start one of those builds \
         (./builds/<commit>/mork pin <commit>) and finish or close that work before upgrading.",
        names.join(", "),
        mork_types::mini::PROTOCOLS
    ))
}

fn mini_speakers(home: &Home, own: &str, proto: u32) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(home.builds()) else { return Vec::new() };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            let m = super::manifest(home, &name).filter(|m| m.commit == name)?;
            let speaks = m.mini_protocols.as_deref().is_some_and(|p| p.contains(&proto));
            (speaks && m.commit != own).then(|| m.commit.chars().take(7).collect())
        })
        .collect();
    out.sort();
    out
}
