//! The `sbx` program, and the one Docker Sandbox Mork makes with it: its Git source, its creation and start, and its
//! removal, each only after Docker's own report proves the sandbox is the one Mork made.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use mork_types::relay::{PROTOCOL, Settings};
use mork_types::sandbox::{Key, Vm};

use super::launch;
use super::work::{BundleIn, fetch_in, git, git_no_hooks};
use crate::clock;

// Everything `sbx` is given of the operator's environment: no agent socket, telemetry or settings value.
const ENV: [&str; 11] = [
    "HOME",
    "PATH",
    "LANG",
    "USER",
    "LOGNAME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
];
// Where the relay lives in the VM, whose every process is the builder's own.
const RELAY: &str = "umask 022 && mkdir -p /usr/local/lib/mork /etc/mork && cat > /usr/local/lib/mork/mork.new \
                     && chmod 755 /usr/local/lib/mork/mork.new && mv /usr/local/lib/mork/mork.new /usr/local/lib/mork/mork";
const SETTINGS: &str = "umask 022 && cat > /etc/mork/relay.json \
                        && printf '#!/bin/sh\\nexec /usr/local/lib/mork/mork relay /etc/mork/relay.json \"$@\"\\n' \
                        > /usr/local/bin/mork && chmod 755 /usr/local/bin/mork";
const HAS: &str = "if [ -d \"$1\" ]; then echo yes; else echo no; fi";
const UNPACK: &str = "umask 022 && rm -rf \"$1.new\" && mkdir -p \"$1.new\" && tar -xf - -C \"$1.new\" \
                      && mv \"$1.new\" \"$1\"";
const SETUP: &str = "cd \"$1\" && git config user.name \"$2\" && git config user.email \"$3\" || exit 1
if [ \"$(git symbolic-ref -q --short HEAD)\" != \"$4\" ]; then git branch -q -f --no-track \"$4\" \"origin/$4\"; fi";
const CONFIG_OUT: &str =
    "f=\"${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json\"; if [ -e \"$f\" ]; then cat \"$f\"; else echo '{}'; fi";
const CONFIG_IN: &str = "umask 077 && f=\"${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json\" && cat > \"$f.mork\" \
                         && mv \"$f.mork\" \"$f\"";
// The host's loopback, as Docker names it in every VM.
const HOST: &str = "host.docker.internal";
const VERSION: &str = "v0.57.";
const CALL: Duration = Duration::from_secs(60);
pub(super) const COPY: Duration = Duration::from_secs(5 * 60);
// The first creation downloads the agent's image.
const CREATE: Duration = Duration::from_secs(15 * 60);
// How long a creation nobody saw answered may still take to show up in Docker's list.
const LATE: Duration = Duration::from_secs(30);

/// The operator's variables a sandbox job runs with, from this process's environment.
pub fn host_env() -> BTreeMap<String, String> {
    ENV.iter().filter_map(|k| Some(((*k).to_owned(), std::env::var(k).ok()?))).collect()
}

/// Mork's own program in every sandbox, which runs the hooks of its Claude.
pub const PROGRAM: &str = "/usr/local/lib/mork/mork";

/// Where a sandbox holds the skills this host keeps at `skills`.
pub fn skills_at(skills: &Path) -> Option<String> {
    Some(format!("/usr/local/lib/mork/skills/{}", skills.file_name()?.to_str()?))
}

/// The sandbox as Mork saved it: `id` is Docker's, unknown until a creation was read back.
#[derive(Debug, Clone, Copy)]
pub struct Owned<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub id: Option<&'a str>,
}

impl<'a> Owned<'a> {
    pub fn of(vm: &'a Vm) -> Self {
        Self { name: &vm.name, source: &vm.source, id: vm.id.as_deref() }
    }
}

/// What a new sandbox's clone starts from, each commit in a bundle.
pub struct Source<'a> {
    pub branch: &'a str,
    pub start: &'a BundleIn,
    pub base: &'a str,
    /// The base's tip, when the card starts elsewhere.
    pub tip: Option<&'a BundleIn>,
}

pub struct Limits<'a> {
    pub cpus: u32,
    pub memory: &'a str,
}

/// What Docker shows of a sandbox Mork made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Running, its process API at this socket.
    Up(PathBuf),
    Stopped,
    /// None of its name, or another's.
    Gone,
}

/// What a sandbox gets at its first start: its relay, and its clone's own settings.
pub struct Fresh<'a> {
    pub relay: Relay<'a>,
    pub clone: &'a CloneSetup,
}

/// The author of a new sandbox's commits, and the base its clone keeps a local branch of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneSetup {
    pub author: (String, String),
    pub base: String,
}

/// What a new sandbox's relay is made of.
pub struct Relay<'a> {
    /// This build's own binary, which runs in the VM too.
    pub bin: &'a Path,
    pub port: u16,
    pub key: &'a Key,
}

/// Runs `sbx`, recording each call in the Mork home at `home`.
pub struct Sbx<'a> {
    pub home: &'a Path,
}

impl Sbx<'_> {
    pub(super) fn run(&self, args: &[&str], timeout: Duration) -> Result<String, String> {
        self.fed(args, timeout, Stdio::null())
    }

    pub(super) fn fed(&self, args: &[&str], timeout: Duration, input: Stdio) -> Result<String, String> {
        self.piped(args, timeout, input, Stdio::piped())
    }

    pub(super) fn piped(
        &self,
        args: &[&str],
        timeout: Duration,
        input: Stdio,
        output: Stdio,
    ) -> Result<String, String> {
        let argv: Vec<&str> = ["sbx", "--no-input"].iter().chain(args).copied().collect();
        let env: Vec<(String, String)> = host_env().into_iter().collect();
        let what = format!("sbx {}", args.iter().take(2).copied().collect::<Vec<_>>().join(" "));
        let out = launch::short_clean(self.home, &argv, Path::new("/"), timeout, &env, input, output)
            .map_err(|e| format!("{what} couldn't run: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let words = String::from_utf8_lossy(&out.stderr);
        let said: Vec<&str> = words.lines().filter(|l| !l.starts_with("info:")).map(str::trim).collect();
        Err(format!("{what} failed ({}): {}", out.status, said.join(" ")))
    }

    fn json(&self, args: &[&str]) -> Result<Value, String> {
        let text = self.run(args, CALL)?;
        serde_json::from_str(&text).map_err(|e| format!("sbx {} answered no valid JSON: {e}", args[0]))
    }

    // The daemon's own local socket, which serves its process API.
    fn socket(&self) -> Result<PathBuf, String> {
        let status = self.json(&["daemon", "status", "--json"])?;
        let socket = status["socket"].as_str().filter(|s| status["status"] == "running" && !s.is_empty());
        socket.map(PathBuf::from).ok_or_else(|| "Docker Sandboxes isn't running".into())
    }

    /// What Docker shows of the sandbox now; an error when it gives no answer to go by. Starts nothing.
    pub fn shown(&self, own: Owned<'_>) -> Result<Shown, String> {
        let socket = self.socket()?;
        let seen = match self.inspect(own.name) {
            Ok(seen) => seen,
            Err(_) if !self.listed(own.name)? => return Ok(Shown::Gone),
            Err(e) => return Err(e),
        };
        if proven(&seen, own).is_err() {
            return Ok(Shown::Gone);
        }
        match seen["state"].as_str() {
            Some("running") => Ok(Shown::Up(socket)),
            Some("stopped") => Ok(Shown::Stopped),
            state => Err(format!("Docker shows the sandbox {}", state.unwrap_or("in no state"))),
        }
    }

    /// Claude's configuration in the sandbox; an empty one when it has none yet.
    pub fn claude_config(&self, name: &str) -> Result<Value, String> {
        let text = self.run(&["exec", name, "sh", "-c", CONFIG_OUT], CALL)?;
        serde_json::from_str(&text).map_err(|_| "Claude's configuration in the sandbox isn't JSON".to_owned())
    }

    pub fn put_claude_config(&self, name: &str, config: &Value) -> Result<(), String> {
        let input = piped(config.to_string().into_bytes())?;
        self.fed(&["exec", "-i", name, "sh", "-c", CONFIG_IN], CALL, input).map(|_| ())
    }

    // Asked first and before anything else: other commands may start the daemon, which would die with this job.
    pub(super) fn running(&self) -> Result<(), String> {
        let status = self.json(&["daemon", "status", "--json"])?;
        if status["status"] == "running" {
            return Ok(());
        }
        Err("Docker Sandboxes isn't running: start it with `sbx daemon start`, then try again".into())
    }

    /// Whether the pilot may make a sandbox here: nothing is changed, and the first thing missing is named.
    pub fn ready(&self) -> Result<(), String> {
        self.running()?;
        let version = self.json(&["version", "--json"])?;
        for side in ["client", "server"] {
            let v = version[side]["version"].as_str().unwrap_or("unknown");
            if !v.starts_with(VERSION) {
                return Err(format!("the pilot needs Docker Sandboxes 0.57, and its {side} is {v}"));
            }
        }
        let backend = self.json(&["settings", "get", "--json", "feature.runtime-backend"])?;
        if backend["value"]["enabled"] != true {
            return Err("the pilot needs Docker's experimental feature.runtime-backend, which is off".into());
        }
        signed_in(&self.json(&["secret", "ls", "--global", "--json"])?)
    }

    pub(super) fn listed(&self, name: &str) -> Result<bool, String> {
        let all = self.json(&["ls", "--json"])?;
        let all = all.as_array().ok_or("sbx ls answered no list")?;
        Ok(all.iter().any(|s| s["name"] == name))
    }

    fn inspect(&self, name: &str) -> Result<Value, String> {
        self.json(&["inspect", name, "--json"])
    }

    /// Makes the sandbox, or adopts the one an interrupted creation left: its ID, or `foreign` when another's
    /// sandbox has the name.
    pub fn create(&self, own: Owned<'_>, source: &Source<'_>, limits: &Limits<'_>) -> Result<Value, String> {
        self.ready()?;
        let adopted = self.listed(own.name)?;
        if !adopted {
            make_source(Path::new(own.source), source)?;
            let cpus = limits.cpus.to_string();
            let args = [
                "create",
                "claude",
                own.source,
                "--clone",
                "--name",
                own.name,
                "--cpus",
                &cpus,
                "--memory",
                limits.memory,
                "--skills",
                "off",
                "--static-mcp",
                "none",
                "--no-progress",
            ];
            self.run(&args, CREATE)?;
        }
        let seen = self.inspect(own.name)?;
        match proven(&seen, own) {
            Err(_) if adopted => return Ok(json!({"foreign": true})),
            result => result?,
        }
        sealed(&seen, own.source)?;
        Ok(json!({"id": seen["id"], "adopted": adopted}))
    }

    /// Keeps the proven sandbox up without a session, with this build's `skills` in it; one never started so gets its
    /// `fresh` relay.
    pub fn start(&self, own: Owned<'_>, fresh: Option<&Fresh<'_>>, skills: Option<&Path>) -> Result<Value, String> {
        self.running()?;
        let seen = self.inspect(own.name)?;
        proven(&seen, own)?;
        sealed(&seen, own.source)?;
        if fresh.is_none() && up(&seen) {
            self.bring(own.name, skills)?;
            self.deliver(own)?;
            return Ok(json!({"started": false}));
        }
        self.detach(own)?;
        if let Some(fresh) = fresh {
            self.install(own.name, &fresh.relay)?;
            let ((name, email), base) = (&fresh.clone.author, &fresh.clone.base);
            self.run(&["exec", own.name, "sh", "-c", SETUP, "sh", own.source, name, email, base], CALL)?;
        }
        self.bring(own.name, skills)?;
        self.deliver(own)?;
        self.reaches(own.name)?;
        let relay = fresh.map(|_| PROTOCOL);
        Ok(json!({"started": true, "relay": relay}))
    }

    fn detach(&self, own: Owned<'_>) -> Result<(), String> {
        self.run(&["run", "--detach", "--name", own.name], CALL)?;
        let seen = self.inspect(own.name)?;
        proven(&seen, own)?;
        if !up(&seen) {
            return Err(format!("sandbox {} didn't stay up", own.name));
        }
        Ok(())
    }

    /// Has the proven sandbox up for a command in it: whether it had to be started.
    pub(super) fn awake(&self, own: Owned<'_>) -> Result<bool, String> {
        self.running()?;
        let seen = self.inspect(own.name)?;
        proven(&seen, own)?;
        if up(&seen) {
            return Ok(false);
        }
        self.detach(own).map(|()| true)
    }

    // Their folder is named by its content, so one that is there needs no second copy.
    fn bring(&self, name: &str, skills: Option<&Path>) -> Result<(), String> {
        let Some((from, at)) = skills.and_then(|s| Some((s, skills_at(s)?))) else { return Ok(()) };
        if self.run(&["exec", "-u", "root", name, "sh", "-c", HAS, "sh", &at], CALL)?.trim() == "yes" {
            return Ok(());
        }
        let packed = from.display().to_string();
        let tar = ["tar", "-C", &packed, "--owner=0", "--group=0", "--mode=a+rX,go-w", "-cf", "-", "."];
        let env: Vec<(String, String)> = host_env().into_iter().collect();
        let out = launch::short_clean(self.home, &tar, Path::new("/"), CALL, &env, Stdio::null(), Stdio::piped())
            .map_err(|e| format!("the skills couldn't be packed: {e}"))?;
        if !out.status.success() {
            return Err(format!("the skills couldn't be packed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        self.fed(&["exec", "-i", "-u", "root", name, "sh", "-c", UNPACK, "sh", &at], COPY, piped(out.stdout)?)
            .map(|_| ())
    }

    fn install(&self, name: &str, relay: &Relay<'_>) -> Result<(), String> {
        let bin = std::fs::File::open(relay.bin).map_err(|e| format!("{}: {e}", relay.bin.display()))?;
        self.fed(&["exec", "-i", "-u", "root", name, "sh", "-c", RELAY], COPY, bin.into())?;
        let settings = Settings { host: HOST.into(), port: relay.port, key: relay.key.clone() };
        let input = piped(serde_json::to_vec(&settings).map_err(|e| e.to_string())?)?;
        self.fed(&["exec", "-i", "-u", "root", name, "sh", "-c", SETTINGS], CALL, input)?;
        self.run(&["policy", "allow", "network", "--sandbox", name, &format!("localhost:{}", relay.port)], CALL)
            .map(|_| ())
    }

    // A command from inside answered by this Mork proves the binary, the port's rule, the way out and the key at once.
    fn reaches(&self, name: &str) -> Result<(), String> {
        let asked = self.run(&["exec", name, "timeout", "30", "mork", "manual"], CALL);
        asked.map(|_| ()).map_err(|e| format!("a command from inside the sandbox got no answer from Mork: {e}"))
    }

    /// Removes the proven sandbox and with it its port's rule, the volumes kept for its name and its source folder; one
    /// Docker doesn't list is gone.
    pub fn remove(&self, own: Owned<'_>) -> Result<Value, String> {
        self.running()?;
        let found = self.shows_up(own)?;
        if found {
            proven(&self.inspect(own.name)?, own)?;
            self.run(&["rm", "--force", own.name], CALL)?;
            if self.listed(own.name)? {
                return Err(format!("Docker still lists sandbox {} after removing it", own.name));
            }
        }
        // Read even with the sandbox gone: a removal that failed halfway left the volumes for its retry.
        let kept = self.run(&["volume", "ls", "--quiet", "--sandbox", own.name], CALL)?;
        let volumes: Vec<&str> = kept.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        for volume in &volumes {
            self.run(&["volume", "rm", "--force", volume], CALL)?;
        }
        match std::fs::remove_dir_all(own.source) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", own.source)),
            _ => {}
        }
        Ok(json!({"found": found, "volumes": volumes.len()}))
    }

    fn shows_up(&self, own: Owned<'_>) -> Result<bool, String> {
        let since: Instant = clock::instant();
        loop {
            if self.listed(own.name)? {
                return Ok(true);
            }
            if own.id.is_some() || clock::elapsed(since) >= LATE {
                return Ok(false);
            }
            clock::sleep(Duration::from_secs(2));
        }
    }
}

// Written on a thread: what a pipe holds at once is less than a configuration may be.
pub(super) fn piped(bytes: Vec<u8>) -> Result<Stdio, String> {
    let (reader, mut writer) = std::io::pipe().map_err(|e| format!("a pipe into the sandbox: {e}"))?;
    std::thread::spawn(move || {
        let _ = writer.write_all(&bytes);
    });
    Ok(reader.into())
}

// Docker gives a global secret to every sandbox, so any but Claude's own sign-in would reach this one.
fn signed_in(all: &Value) -> Result<(), String> {
    let secrets = all["secrets"].as_array().ok_or("sbx secret ls answered no list of secrets")?;
    let custom = all["custom_secrets"].as_array().ok_or("sbx secret ls answered no list of custom secrets")?;
    let claude = |s: &&Value| s["type"] == "service" && s["name"] == "anthropic";
    let others = secrets.iter().filter(|s| !claude(s)).chain(custom).count();
    if others > 0 {
        return Err(format!(
            "Docker holds {others} global secret(s) besides Claude's, and every sandbox would get them: remove them first"
        ));
    }
    if secrets.is_empty() {
        return Err("Docker holds no Claude sign-in: sign in to Claude in Docker Sandboxes first".into());
    }
    Ok(())
}

// A name proves nothing: the one-time source folder does, and Docker's ID once it is known.
fn proven(seen: &Value, own: Owned<'_>) -> Result<(), String> {
    let id = seen["id"].as_str().filter(|id| !id.is_empty());
    let differs = if seen["name"] != own.name {
        "name"
    } else if seen["workspace"] != own.source || seen["source_repo_dir"] != own.source {
        "source folder"
    } else if id.is_none() || own.id.is_some_and(|known| id != Some(known)) {
        "ID"
    } else {
        return Ok(());
    };
    Err(format!("sandbox {} isn't the one Mork made: its {differs} differs, and nothing was touched", own.name))
}

fn sealed(seen: &Value, source: &str) -> Result<(), String> {
    let mounts = seen["host_mounts"].as_array().ok_or("sbx inspect doesn't list the sandbox's host folders")?;
    if !mounts.iter().all(|m| m["host_path"] == source && m["read_only"] == true) {
        return Err("the sandbox shows a host folder besides its read-only source".into());
    }
    if seen["mcp_servers"].as_array().is_none_or(|s| !s.is_empty()) {
        return Err("the sandbox has MCP servers of the host".into());
    }
    if !seen["auth_mode"].as_str().is_some_and(|m| m.starts_with("oauth")) {
        return Err("the sandbox doesn't use Docker's Claude sign-in".into());
    }
    Ok(())
}

// Without `detached`, Docker stops a sandbox soon after its last session.
fn up(seen: &Value) -> bool {
    seen["state"] == "running" && seen["detached"] == true
}

fn make_source(dir: &Path, source: &Source<'_>) -> Result<(), String> {
    let words = |e: std::io::Error| format!("{}: {e}", dir.display());
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(words)?;
    }
    std::fs::create_dir_all(dir).map_err(words)?;
    let made = || {
        git(dir, &["init", "-q", "--template=", "-b", source.branch])?;
        fetch_in(dir, source.start)?;
        git_no_hooks(dir, &["checkout", "-q", "-B", source.branch, &source.start.into])?;
        let tip = match source.tip {
            Some(tip) => {
                fetch_in(dir, tip)?;
                &tip.into
            }
            None => &source.start.into,
        };
        if source.base != source.branch {
            git(dir, &["branch", "-q", "--no-track", source.base, tip])?;
        }
        for r in [&source.start.into, tip] {
            git(dir, &["update-ref", "-d", r])?;
        }
        Ok(())
    };
    made().map_err(|e: super::work::WorkError| e.to_string())
}
