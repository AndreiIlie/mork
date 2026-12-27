// The protocols a target build speaks to what outlives a reload, a sandbox's relay and a container's Mini-Mork: asked of
// the target's binary when the installer of its manifest didn't know them.

use std::path::Path;
use std::time::Duration;

use mork_core::maintenance::reload::{self, Refusal};
use serde_json::Value;

use super::{BuildError, Manifest, binary};
use crate::jobs::launch;
use crate::paths::Home;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spoken {
    Relay,
    Mini,
}

/// The lists a manifest doesn't have: an empty one that it has is final.
pub(super) struct Omitted {
    relay: bool,
    mini: bool,
}

impl Omitted {
    pub fn by(manifest: Option<&Manifest>) -> Self {
        let without = |of: fn(&Manifest) -> bool| manifest.is_some_and(of);
        Self { relay: without(|m| m.relay_protocols.is_none()), mini: without(|m| m.mini_protocols.is_none()) }
    }

    /// Which list to ask the target for, once, when a refusal rests on one it omits.
    pub fn take(&mut self, why: &Refusal) -> Option<Spoken> {
        let (omitted, what) = match why {
            Refusal::Relay { .. } => (&mut self.relay, Spoken::Relay),
            Refusal::Mini { .. } => (&mut self.mini, Spoken::Mini),
            _ => return None,
        };
        std::mem::take(omitted).then_some(what)
    }
}

impl Spoken {
    fn key(self) -> &'static str {
        match self {
            Self::Relay => "relay_protocols",
            Self::Mini => "mini_protocols",
        }
    }

    fn unknown(self, reason: impl std::fmt::Display) -> BuildError {
        let what = match self {
            Self::Relay => "relay",
            Self::Mini => "container",
        };
        BuildError::Bad(format!("the target build's {what} support couldn't be established: {reason}"))
    }

    pub fn set(self, manifest: &mut reload::Manifest, protocols: Vec<u32>) {
        match self {
            Self::Relay => manifest.relay_protocols = protocols,
            Self::Mini => manifest.mini_protocols = protocols,
        }
    }
}

pub(super) fn of_target(home: &Home, full: &str, what: Spoken) -> Result<Vec<u32>, BuildError> {
    let bin = binary(home, full);
    let program = bin.to_str().ok_or_else(|| what.unknown("the target build's path isn't UTF-8"))?;
    let output = launch::short(home.root(), &[program, "version", "--json"], Path::new("."), Duration::from_secs(5))
        .map_err(|e| what.unknown(e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let why = format!("version --json exited {}", output.status);
        return Err(match stderr.trim() {
            "" => what.unknown(why),
            detail => what.unknown(format!("{why}: {detail}")),
        });
    }
    parsed(full, &output.stdout, what)
}

fn parsed(full: &str, stdout: &[u8], what: Spoken) -> Result<Vec<u32>, BuildError> {
    let v: Value =
        serde_json::from_slice(stdout).map_err(|e| what.unknown(format!("version --json output isn't JSON: {e}")))?;
    if !v.is_object() {
        return Err(what.unknown("version --json output isn't a JSON object"));
    }
    match v.get("commit").and_then(Value::as_str) {
        Some(got) if got == full => {}
        Some(got) => return Err(what.unknown(format!("version --json reported commit `{got}`, not {full}"))),
        None => return Err(what.unknown("version --json reported no commit")),
    }
    match v.get("dirty").and_then(Value::as_bool) {
        Some(false) => {}
        Some(true) => return Err(what.unknown("version --json reported dirty true")),
        None => return Err(what.unknown("version --json didn't report dirty as false")),
    }
    let malformed = || what.unknown(format!("version --json reported malformed {}", what.key()));
    match v.get(what.key()) {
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
