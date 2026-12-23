// Docker's process API of the local daemon, for one sandbox: its processes started, found, signalled and read.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use crate::jobs::docker_attach::AttachError;
use crate::jobs::docker_attach::http::{self, MAX_JSON_BODY, Response, Upgraded};

const TAG: &str = "mork-turn";
const PROTOCOL: &str = "sandboxes.v1";
const CALL: Duration = Duration::from_secs(30);

/// Why Docker gave no answer to go on: only `Missing` says something about the process.
#[derive(Debug)]
pub enum Trouble {
    /// No answer, or one that may change: ask again.
    Uncertain(String),
    Missing(String),
    /// Docker no longer has the output asked for.
    Behind,
    /// An answer that asking again won't change.
    Refused(String),
}

impl Trouble {
    pub fn words(&self) -> &str {
        match self {
            Self::Uncertain(w) | Self::Missing(w) | Self::Refused(w) => w,
            Self::Behind => "Docker no longer has the output asked for",
        }
    }
}

impl From<AttachError> for Trouble {
    fn from(e: AttachError) -> Self {
        Self::Uncertain(e.to_string())
    }
}

/// What a process is started as.
pub struct Start<'a> {
    pub argv: &'a [String],
    pub env: Value,
    pub cwd: &'a str,
    /// Names it among the sandbox's processes, and keeps a repeated request from starting a second one.
    pub label: &'a str,
}

/// A process some turn started.
pub struct Found {
    pub id: String,
    pub label: String,
    pub running: bool,
}

pub struct Api {
    pub socket: PathBuf,
    pub sandbox: String,
}

fn trouble(r: &Response) -> Trouble {
    let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    let (code, message) = (&body["error"]["code"], &body["error"]["message"]);
    let words = format!("Docker answered {}: {}", r.status, message.as_str().unwrap_or("no reason"));
    // A daemon whose process API is off answers 404 too, without the API's own code: that says nothing of a process.
    match (r.status, code.as_str()) {
        (404, Some("not_found")) => Trouble::Missing(words),
        (404, _) => Trouble::Refused("Docker's process API is off: feature.runtime-backend isn't active".into()),
        (_, Some("failed_precondition")) => Trouble::Behind,
        (400 | 401 | 403 | 405 | 413 | 415 | 422 | 501, _) => Trouble::Refused(words),
        _ => Trouble::Uncertain(words),
    }
}

impl Api {
    fn path(&self, rest: &str) -> String {
        format!("/v0/sandboxes/{}{rest}", self.sandbox)
    }

    fn call(&self, method: &str, rest: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value, Trouble> {
        let body = body.map(|b| b.to_string().into_bytes());
        let target = self.path(rest);
        let r = http::request_with(&self.socket, method, &target, headers, body.as_deref(), MAX_JSON_BODY, Some(CALL))?;
        if !(200..300).contains(&r.status) {
            return Err(trouble(&r));
        }
        serde_json::from_slice(&r.body).map_err(|e| Trouble::Uncertain(format!("Docker's answer isn't JSON: {e}")))
    }

    /// Whether the process API serves this sandbox, and under no other name than `name`.
    pub fn serves(&self, name: &str) -> Result<(), Trouble> {
        let seen = self.call("GET", "", &[], None)?;
        if seen["id"] == self.sandbox.as_str() && seen["display_name"].as_str().is_none_or(|n| n == name) {
            return Ok(());
        }
        Err(Trouble::Refused("Docker's process API shows another sandbox under this one's ID".into()))
    }

    /// The processes started for turns, those that ended included while Docker remembers them.
    pub fn turns(&self) -> Result<Vec<Found>, Trouble> {
        let all = self.call("GET", &format!("/processes?filter=tag%3D{TAG}"), &[], None)?;
        let all = all["processes"].as_array().ok_or_else(|| Trouble::Uncertain("Docker listed no processes".into()))?;
        let of = |p: &Value| {
            let label = p["label"].as_str().unwrap_or_default().to_owned();
            Some(Found { id: p["id"].as_str()?.to_owned(), label, running: p["status"] == "running" })
        };
        all.iter()
            .map(|p| of(p).ok_or_else(|| Trouble::Uncertain("Docker listed a process without an ID".into())))
            .collect()
    }

    /// Starts a process and says its ID; `turn` marks it as one of [`Api::turns`].
    pub fn start(&self, start: &Start<'_>, turn: bool) -> Result<String, Trouble> {
        let tag = if turn { TAG } else { "mork-check" };
        let body = json!({"cmd": start.argv, "env": start.env, "working_dir": start.cwd, "user": "agent",
            "tag": tag, "label": start.label});
        let made = self.call("POST", "/processes", &[("Idempotency-Key", start.label)], Some(&body))?;
        let id = made["id"].as_str().map(str::to_owned);
        id.ok_or_else(|| Trouble::Uncertain("Docker started a process without an ID".into()))
    }

    /// Whether the process runs still.
    pub fn running(&self, process: &str) -> Result<bool, Trouble> {
        match self.call("GET", &format!("/processes/{process}"), &[], None)?["status"].as_str() {
            Some("running") => Ok(true),
            Some("exited") => Ok(false),
            _ => Err(Trouble::Uncertain("Docker didn't say whether the process runs".into())),
        }
    }

    pub fn signal(&self, process: &str, signal: &str) -> Result<(), Trouble> {
        self.call("POST", &format!("/processes/{process}/signal"), &[], Some(&json!({"signal": signal}))).map(|_| ())
    }

    /// The next page of output after chunk `from`.
    pub fn output(&self, process: &str, from: u64) -> Result<Value, Trouble> {
        self.call("GET", &format!("/processes/{process}/output?resume_from={from}&max_bytes=524288"), &[], None)
    }

    /// The chunk after which Docker still has the output, when it says so.
    pub fn oldest(&self, process: &str) -> Result<Option<u64>, Trouble> {
        let v =
            self.call("GET", &format!("/processes/{process}/output?oldest_available=true&max_bytes=0"), &[], None)?;
        Ok(v["retention"]["oldest_available_cursor"].as_str().and_then(|n| n.parse().ok()))
    }

    pub fn interact(&self, process: &str, key: &str) -> Result<Upgraded, Trouble> {
        let target = self.path(&format!("/processes/{process}/interact"));
        http::upgrade_websocket(&self.socket, &target, PROTOCOL, key)?.map_err(|r| trouble(&r))
    }
}
