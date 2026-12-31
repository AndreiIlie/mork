//! What Mork's own host programs and every job's spec are made from: the home, the running binary and the
//! environment. Made once at start.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mork_types::config::Config;
use mork_types::job::{JobKind, JobSpec, Launch, WallMode};
use mork_types::{AgentKey, JobId};

use crate::paths::Home;

/// Environment variables required for every Claude turn; they outrank Claude Code's settings.
pub const CLAUDE_ENV: [(&str, &str); 3] = [
    ("CLAUDE_CODE_DISABLE_DEFERRED_TOOL_RESUME", "1"),
    // No notes of a seat's own: its memory is the session, the record, the cards and the manuals (fac-25).
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    // Its planner, TaskCreate and the rest, which a headless Claude leaves off (fac-127).
    ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
];

/// Everything a job's spec is made from.
#[derive(Debug, Clone)]
pub struct Context {
    pub home: Home,
    pub config: Config,
    /// The running binary.
    pub bin: PathBuf,
    /// How the supervisor starts every job: the engine's start chooses (fac-143).
    pub launch: Launch,
    pub lang: String,
    pub user: String,
    pub telemetry: BTreeMap<String, String>,
    /// The running binary's skills as the engine wrote them out at start (fac-88); none elsewhere.
    pub skills: Option<PathBuf>,
}

impl Context {
    /// Reads the app's environment.
    pub fn new(home: Home, config: Config, bin: PathBuf, telemetry: BTreeMap<String, String>) -> Self {
        let var = |k: &str, d: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_owned());
        Self {
            home,
            config,
            bin,
            launch: Launch::Plain,
            lang: var("LANG", "C.UTF-8"),
            user: var("USER", "mork"),
            telemetry,
            skills: None,
        }
    }

    pub fn bin_dir(&self) -> String {
        self.bin.parent().map(|p| p.display().to_string()).unwrap_or_default()
    }

    // `PATH`: the binary's folder, each toolchain's `bin` in order, then the system's.
    fn path_var(&self) -> String {
        let mut parts = vec![self.bin_dir()];
        for t in &self.config.mork.toolchains {
            if let Some(bin) = &t.bin {
                parts.push(Path::new(&t.path).join(bin).display().to_string());
            }
        }
        parts.push("/usr/local/bin:/usr/bin:/bin".into());
        parts.join(":")
    }

    /// What an account command of Mork's own starts from, naming no job, seat or socket.
    pub fn host_env(&self) -> BTreeMap<String, String> {
        let mut e = BTreeMap::from([
            ("PATH".to_owned(), self.path_var()),
            ("LANG".to_owned(), self.lang.clone()),
            ("USER".to_owned(), self.user.clone()),
            ("LOGNAME".to_owned(), self.user.clone()),
            ("SHELL".to_owned(), "/bin/bash".to_owned()),
            ("TMPDIR".to_owned(), "/tmp".to_owned()),
        ]);
        e.extend(self.telemetry.clone());
        e.extend(self.config.mork.env.clone());
        e
    }

    /// A job's spec, which its container's work or its own environment is then added to.
    pub fn spec(&self, id: &JobId, kind: JobKind, owner: &AgentKey, argv: Vec<String>, now: i64) -> JobSpec {
        JobSpec {
            format: mork_types::job::JOB_FORMAT,
            id: id.clone(),
            kind,
            owner: owner.clone(),
            argv,
            cwd: "/".to_owned(),
            host_cwd: None,
            mounts: Vec::new(),
            env: BTreeMap::new(),
            ports: None,
            net: None,
            wall: WallMode::None,
            mork_bin: self.bin.display().to_string(),
            created_ms: now,
            launch: self.launch,
            live: None,
            sandbox: None,
            container: None,
            retired_bwrap: (),
        }
    }
}
