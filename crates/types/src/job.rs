//! A job's records: the files of its folder (1.4.2).

use crate::ids::{AgentKey, JobId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// An ordinary job's format (`job.json`'s `format`), the one every build reads.
pub const JOB_FORMAT: u32 = 1;

/// The job formats this build can run.
pub const JOB_FORMATS: [u32; 1] = [JOB_FORMAT];

/// The kinds of job (1.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    Turn,
    Check,
    Build,
    Bundle,
    Install,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Check => "check",
            Self::Build => "build",
            Self::Bundle => "bundle",
            Self::Install => "install",
        }
    }
}

/// `job.json`: written by the engine before the job starts. `format` alone says whether a build can run it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    pub format: u32,
    pub id: JobId,
    pub kind: JobKind,
    pub owner: AgentKey,
    pub argv: Vec<String>,
    /// The folder a job on the host runs in.
    pub cwd: String,
    /// The whole environment of a job on the host.
    pub env: BTreeMap<String, String>,
    /// The binary of the build that made the job, kept while the job is unsettled.
    pub mork_bin: String,
    pub created_ms: i64,
    /// How the supervisor starts it: in the work slice, niced, or as it is (fac-143).
    #[serde(default)]
    pub launch: Launch,
    /// How a turn's input is spoken to its CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
    /// A turn or work in a Docker container: `argv` is the container's, `cwd` and `env` unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<InContainer>,
}

/// The container a turn, or Mork's own work, runs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InContainer {
    pub name: String,
    /// The variables its CLI gets beside the container's own.
    pub env: BTreeMap<String, String>,
    /// The folder it starts in, or the image's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// How a live turn's stdin is spoken (fac-389): the prompt first, each message delivered after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cli", rename_all = "lowercase")]
pub enum Live {
    /// Claude's stream-json input, on its `session`.
    Claude { session: String },
    /// Codex's app-server: `thread` resumed, or a new one; `images` always empty, as a Mini-Mork reads it. `model` and `effort`, its
    /// command line's, are said again on the thread, whose saved settings would win (fac-637); none before fac-637.
    Codex {
        thread: Option<String>,
        images: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<crate::config::Effort>,
    },
    /// agy in a container, whose input is the prompt's one line and then ends: it takes no message while it works.
    Agy,
    /// Vibe's app-server: `session` resumed, else a new session under `new_session`.
    Vibe {
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_session: Option<String>,
        cwd: String,
        images: Vec<String>,
        model: String,
        effort: crate::config::Effort,
        #[serde(default)]
        web: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<String>,
    },
}

/// How a job's process is started (fac-143).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Launch {
    /// As it is, before the engine's start chooses, and a job.json written before fac-143.
    #[default]
    Plain,
    /// In `mork_work.slice`, through `systemd-run --user --scope`.
    Slice,
    /// Under `nice -n 19 ionice -c3`, where `systemd-run --user` isn't available.
    Nice,
}

/// `claim.json`: who claimed the job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub pid: i32,
    pub start_time: u64,
    pub boot_id: String,
}

/// `run.json`: the job that the supervisor started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    /// The job's process group.
    pub pgid: Option<i32>,
}

/// `exit.json`: written once, after every process of the job is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitRecord {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub ended_ms: i64,
    pub stopped: bool,
    /// Processes that wouldn't die.
    pub left: Vec<i32>,
    /// Why the job couldn't start or the work in its container couldn't finish.
    pub error: Option<String>,
    /// What was lost of a seat's turn. For Mork's own work this means Docker lost the container itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<String>,
}

/// `[slice]` of `mork.toml`: the weights and memory cap of `mork_work.slice`, where every
/// job runs (fac-143).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceConfig {
    /// systemd's `CPUWeight`, 1 to 10000 against the desktop's 100.
    #[serde(default = "d_weight")]
    pub cpu_weight: u32,
    /// systemd's `IOWeight`, 1 to 10000 against the desktop's 100.
    #[serde(default = "d_weight")]
    pub io_weight: u32,
    /// systemd's `MemoryHigh`: a share of the RAM (`75%`) or a size (`24G`).
    #[serde(default = "d_memory_high")]
    pub memory_high: String,
}

impl Default for SliceConfig {
    fn default() -> Self {
        Self { cpu_weight: d_weight(), io_weight: d_weight(), memory_high: d_memory_high() }
    }
}

fn d_weight() -> u32 {
    20
}
fn d_memory_high() -> String {
    "75%".into()
}
