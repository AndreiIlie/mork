//! Vibe's app-server (`vibe-app-server` stdio JSON-RPC): argv, wall guard, seat config, tool restrictions,
//! pre-turn session verification, and live stdin driver (`Live::Vibe`).

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::time::Duration;

use mork_types::config::{Cli, Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH, Seat};
use mork_types::job::WallMode;
use serde_json::{Value, json};

use super::live::Delivery;

pub(crate) const INIT_ID: u64 = 1;
pub(crate) const OPEN_ID: u64 = 2;
pub(crate) const TURN_ID: u64 = 3;
const INTERRUPT_ID: u64 = 4;
// Steers are numbered apart from the handshake and interrupt requests.
const FIRST_STEER: u64 = 100;
// Vibe 3.2.7 requires an explicit empty params object on initialized.
const INITIALIZED_NOTIFICATION: &str = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;

// Built-in and Vibe-provided tools that spawn subagents/sessions, prompt a person, or act outside a Mork seat.
const ALWAYS_DISABLED_TOOLS: &str = "task ask_user_question start_session send_to_session list_sessions read_session \
    rename_session archive_sessions restore_sessions mark_sessions_seen pin_sessions request_answer enter_worktree \
    cron create_goal get_goal update_goal list_projects move_to_project set_pr_auto_fix set_pr_archive_on_merge \
    set_pr_auto_merge attach_pull_request detach_pull_request";

const WEB_DISABLED_TOOLS: [&str; 4] = ["web_search", "web_fetch", "open_url", "connector_web_search_web_search"];

/// Expected session identity and pins verified before any `turn/start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub session: String,
    pub model: String,
    pub effort: Effort,
}

/// Parameters constructing a `Vibe` live stdin driver from `Live::Vibe`.
pub struct StartParams<'a> {
    pub session: Option<&'a str>,
    pub new_session: Option<&'a str>,
    pub cwd: &'a str,
    pub images: &'a [String],
    pub model: &'a str,
    pub effort: Effort,
    pub web: bool,
    pub style: Option<&'a str>,
}

/// Command line for an isolated walled Vibe app-server turn.
pub fn argv() -> Vec<String> {
    vec!["vibe-app-server".into(), "--disable-external-monitoring".into()]
}

/// Refuses a Vibe turn outside a wall regardless of how the seat was selected.
pub fn walled(seat: &Seat, wall: WallMode) -> Result<(), String> {
    if seat.cli == Cli::Vibe && wall == WallMode::None {
        return Err(format!(
            "the `{}` seat would run Vibe unwalled: a Vibe seat runs walled alone, its tools approved unasked",
            seat.name
        ));
    }
    Ok(())
}

/// Minimal per-seat `.vibe/config.toml` disabling MCP and connectors and setting `auto_compact_threshold` when positive.
pub fn seat_config_toml(context_cap: Option<u64>) -> String {
    let mut out = String::from("enable_mcp = false\nenable_connectors = false\n");
    if let Some(cap) = context_cap.filter(|c| *c > 0) {
        out.push_str(&format!("auto_compact_threshold = {cap}\n"));
    }
    out
}

/// Tools disabled via `agentConfig.disabledTools` for a Mork seat.
pub fn disabled_tools(web: bool) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = ALWAYS_DISABLED_TOOLS.split_whitespace().collect();
    if !web {
        out.extend(WEB_DISABLED_TOOLS);
    }
    out
}

/// Whether `actual` confirms `expected`, accepting Vibe's resolved `mistral-5-0-flash` id for `mistral-5-flash`.
pub fn model_matches(expected: &str, actual: &str) -> bool {
    actual == expected || (expected == MISTRAL_5_FLASH && actual == MISTRAL_5_0_FLASH)
}

/// Verifies `initialize` returned no RPC error and bound OIDC credentials.
pub fn verify_init(ev: &Value) -> Result<(), String> {
    if let Some(err) = rpc_error(ev) {
        return Err(format!("vibe initialize failed: {err}"));
    }
    match ev.pointer("/result/cliAuthMechanism").and_then(Value::as_str) {
        Some("oidc") => Ok(()),
        Some(other) => Err(format!("vibe-app-server did not bind OIDC auth (got `{other}`)")),
        None => Err("vibe-app-server initialize omitted cliAuthMechanism".into()),
    }
}

/// Positively confirms session ID, effective model, and explicit reasoning effort before any `turn/start`.
pub fn verify_session(expected: &Expected, ev: &Value) -> Result<(String, String), String> {
    if let Some(err) = rpc_error(ev) {
        return Err(format!("vibe session open failed: {err}"));
    }
    let session = ev.pointer("/result/state/session").ok_or("vibe session response omitted state.session")?;
    let id = session
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("vibe session response omitted session id")?;
    if !expected.session.is_empty() && !id.eq_ignore_ascii_case(&expected.session) {
        return Err(format!("vibe session id mismatch: expected `{}`, got `{id}`", expected.session));
    }
    let model = session
        .get("model")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
        .ok_or("vibe session response omitted effective model")?;
    if !model_matches(&expected.model, model) {
        return Err(format!("vibe model mismatch: expected `{}`, got `{model}`", expected.model));
    }
    let effort = session
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
        .ok_or("vibe session response omitted explicit reasoningEffort")?;
    if effort != expected.effort.as_str() {
        return Err(format!("vibe reasoningEffort mismatch: expected `{}`, got `{effort}`", expected.effort.as_str()));
    }
    if session.pointer("/status/type").and_then(Value::as_str) == Some("archived") {
        return Err("vibe session is archived".into());
    }
    if session.get("readOnlyReason").is_some_and(|v| !v.is_null()) {
        return Err("vibe session is read-only".into());
    }
    Ok((id.to_owned(), model.to_owned()))
}

pub(crate) fn rpc_error(ev: &Value) -> Option<String> {
    let err = ev.get("error").filter(|e| !e.is_null())?;
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("vibe RPC error");
    Some(msg.to_owned())
}

/// Strictly sequential `vibe-app-server` stdio JSON-RPC driver for one Mork turn.
#[derive(Debug)]
pub struct Vibe {
    expected: Expected,
    resuming: bool,
    cwd: String,
    web: bool,
    style: Option<String>,
    prompt: String,
    images: Vec<String>,
    schema: Option<Value>,
    session: Option<String>,
    turn: Option<String>,
    waiting: VecDeque<Delivery>,
    next_id: u64,
    done: bool,
    retrying: bool,
    interrupted: bool,
}

impl Vibe {
    /// Builds the driver and emits only the opening `initialize` request (never pipelining `turn/start`).
    pub fn start(p: StartParams<'_>, prompt: &str, schema: Option<Value>) -> (Self, Vec<String>) {
        let resuming = p.session.is_some();
        let expected_session = p.session.or(p.new_session).unwrap_or_default().to_owned();
        let vibe = Self {
            expected: Expected { session: expected_session, model: p.model.to_owned(), effort: p.effort },
            resuming,
            cwd: p.cwd.to_owned(),
            web: p.web,
            style: p.style.map(str::to_owned),
            prompt: prompt.to_owned(),
            images: p.images.to_vec(),
            schema,
            session: None,
            turn: None,
            waiting: VecDeque::new(),
            next_id: FIRST_STEER,
            done: false,
            retrying: false,
            interrupted: false,
        };
        (vibe, vec![init_request("mork").to_string()])
    }

    /// Processes one JSON-RPC line from `vibe-app-server` stdout and returns any stdin responses.
    pub fn output(&mut self, ev: &Value) -> Vec<String> {
        if self.done {
            return Vec::new();
        }
        let id = ev.get("id");
        if let Some(method) = ev.get("method").and_then(Value::as_str) {
            // Refuse server-initiated requests (such as interactive callbacks) so the turn never hangs.
            if let Some(id) = id {
                let no = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}});
                return vec![no.to_string()];
            }
            self.notification(method, ev.get("params").unwrap_or(&Value::Null));
            return Vec::new();
        }
        match id.and_then(Value::as_u64) {
            Some(INIT_ID) => self.on_init(ev),
            Some(OPEN_ID) => self.on_open(ev),
            Some(TURN_ID) if rpc_error(ev).is_some() => {
                self.done = true;
                Vec::new()
            }
            Some(TURN_ID) => {
                self.turn_known(ev.pointer("/result/turn/id"));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn on_init(&mut self, ev: &Value) -> Vec<String> {
        if verify_init(ev).is_err() {
            self.done = true;
            return Vec::new();
        }
        vec![INITIALIZED_NOTIFICATION.to_owned(), self.open_session()]
    }

    fn on_open(&mut self, ev: &Value) -> Vec<String> {
        let Ok((sid, _model)) = verify_session(&self.expected, ev) else {
            self.done = true;
            return Vec::new();
        };
        self.session = Some(sid.clone());
        vec![self.turn_start(&sid)]
    }

    fn open_session(&self) -> String {
        let agent_config = json!({
            "cwd": self.cwd,
            "headless": true,
            "autoApprove": true,
            "todoPlan": true,
            "trustWorkspace": false,
            "disabledTools": disabled_tools(self.web),
        });
        if self.resuming {
            json!({
                "jsonrpc": "2.0",
                "id": OPEN_ID,
                "method": "session/resume",
                "params": {
                    "sessionId": self.expected.session,
                    "interruptLeftTurn": true,
                    "agentConfig": agent_config,
                }
            })
            .to_string()
        } else {
            let mut params = json!({
                "kind": "normal",
                "model": self.expected.model,
                "reasoningEffort": self.expected.effort.as_str(),
                "sessionOnly": true,
                "agentConfig": agent_config,
            });
            if !self.expected.session.is_empty() {
                params["sessionId"] = json!(self.expected.session);
            }
            json!({"jsonrpc": "2.0", "id": OPEN_ID, "method": "session/start", "params": params}).to_string()
        }
    }

    fn turn_start(&self, session_id: &str) -> String {
        let mut text = String::new();
        if !self.resuming
            && let Some(style) = self.style.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            text.push_str("# Output style\n\n");
            text.push_str(style);
            text.push_str("\n\n");
        }
        text.push_str(&self.prompt);
        if let Some(schema) = &self.schema {
            text.push_str("\n\nReply with one raw JSON object matching this JSON Schema (no surrounding prose):\n");
            text.push_str(&schema.to_string());
            text.push('\n');
        }
        let message = content_blocks(&text, &self.images);
        json!({
            "jsonrpc": "2.0",
            "id": TURN_ID,
            "method": "turn/start",
            "params": {"sessionId": session_id, "message": message}
        })
        .to_string()
    }

    fn notification(&mut self, method: &str, params: &Value) {
        if method == "session/compacted" {
            let old = params.get("oldSessionId").and_then(Value::as_str);
            let new_id = params.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty());
            if let (Some(new_id), true) = (new_id, self.session.as_deref() == old) {
                self.session = Some(new_id.to_owned());
            }
            return;
        }
        if let (Some(root), Some(sid)) = (self.session.as_deref(), params.get("sessionId").and_then(Value::as_str))
            && root != sid
        {
            return;
        }
        match method {
            "turn/started" => self.turn_known(params.pointer("/turn/id")),
            "turn/completed" | "error" => self.done = true,
            "turn/retrying" => self.retrying = true,
            "history/entryAdded" | "history/entryUpdated" if self.retrying && progress_entry(method, params) => {
                self.retrying = false;
            }
            _ => {}
        }
    }

    fn turn_known(&mut self, turn: Option<&Value>) {
        if self.turn.is_none() {
            self.turn = turn.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
        }
    }

    /// Queues a delivered message for steering once the turn is active and not retrying.
    pub fn deliver(&mut self, d: Delivery) {
        if !self.done {
            self.waiting.push_back(d);
        }
    }

    /// Whether a queued steer can be sent now.
    pub fn can_steer(&self) -> bool {
        self.session.is_some() && self.turn.is_some() && !self.done && !self.retrying && !self.interrupted
    }

    /// Pops and formats the next `turn/steer` request.
    pub fn steer(&mut self) -> Option<String> {
        let (sid, tid) = (self.session.as_deref()?, self.turn.as_deref()?);
        let delivery = self.waiting.pop_front()?;
        let id = self.next_id;
        self.next_id += 1;
        let message = content_blocks(&delivery.text, &delivery.images);
        Some(
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "turn/steer",
                "params": {
                    "sessionId": sid,
                    "expectedTurnId": tid,
                    "message": message,
                    "clientUserMessageId": delivery.uuid,
                    "deliveryId": delivery.uuid,
                }
            })
            .to_string(),
        )
    }

    /// Emits `turn/interrupt` once for an active turn when the supervisor is asked to stop.
    pub fn interrupt(&mut self) -> Option<String> {
        if self.done || self.interrupted {
            return None;
        }
        let (sid, tid) = (self.session.as_deref()?, self.turn.as_deref()?);
        self.interrupted = true;
        Some(
            json!({
                "jsonrpc": "2.0",
                "id": INTERRUPT_ID,
                "method": "turn/interrupt",
                "params": {"sessionId": sid, "expectedTurnId": tid}
            })
            .to_string(),
        )
    }

    /// Whether stdin should be closed.
    pub fn done(&self) -> bool {
        self.done
    }
}

fn progress_entry(method: &str, params: &Value) -> bool {
    if method == "history/entryUpdated" {
        return true;
    }
    let Some(entry) = params.get("entry") else { return false };
    match entry.get("type").and_then(Value::as_str) {
        Some("reasoning" | "effect") => true,
        Some("message") => entry.get("role").and_then(Value::as_str) == Some("assistant"),
        _ => false,
    }
}

fn content_blocks(text: &str, images: &[String]) -> Vec<Value> {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    for path in images {
        let Some(mime) = image_mime(path) else { continue };
        let alias = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("image");
        blocks.push(json!({
            "type": "image",
            "attachment": {
                "source": {"kind": "file", "path": path},
                "alias": alias,
                "mimeType": mime,
            }
        }));
    }
    blocks
}

fn image_mime(path: &str) -> Option<&'static str> {
    match Path::new(path).extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn init_request(title: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": INIT_ID,
        "method": "initialize",
        "params": {"clientInfo": {"name": "mork", "title": title, "version": "1", "entrypoint": "cli"}, "capabilities": {}}
    })
}

/// Runs `vibe-app-server` sequentially through `initialize`, ephemeral `session/start`, and `account/read`.
pub fn account_exchange(
    stdin: &mut impl io::Write,
    rx: &std::sync::mpsc::Receiver<String>,
    session_id: &str,
    cwd: &str,
    cut: Duration,
) -> io::Result<Value> {
    let start = crate::clock::instant();
    write_rpc(stdin, init_request("mork vibe billing"))?;
    let init = wait_rpc(rx, INIT_ID, start, cut)?;
    verify_init(&init).map_err(io::Error::other)?;
    write_rpc(stdin, INITIALIZED_NOTIFICATION)?;
    write_rpc(
        stdin,
        json!({
            "jsonrpc": "2.0", "id": OPEN_ID, "method": "session/start",
            "params": {
                "kind": "ephemeral", "sessionId": session_id, "model": MISTRAL_5_FLASH,
                "reasoningEffort": Effort::Max.as_str(), "sessionOnly": true,
                "agentConfig": {"cwd": cwd, "headless": true, "todoPlan": false}
            }
        }),
    )?;
    let started = wait_rpc(rx, OPEN_ID, start, cut)?;
    let sid = started
        .pointer("/result/state/session/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.eq_ignore_ascii_case(session_id))
        .ok_or_else(|| io::Error::other("vibe-app-server session/start returned missing or mismatched session id"))?;
    write_rpc(stdin, json!({"jsonrpc": "2.0", "id": TURN_ID, "method": "account/read", "params": {"sessionId": sid}}))?;
    let account = wait_rpc(rx, TURN_ID, start, cut)?;
    account.get("result").cloned().ok_or_else(|| io::Error::other("vibe-app-server account/read omitted result"))
}

fn write_rpc(stdin: &mut impl io::Write, msg: impl std::fmt::Display) -> io::Result<()> {
    writeln!(stdin, "{msg}")?;
    stdin.flush()
}

fn wait_rpc(
    rx: &std::sync::mpsc::Receiver<String>,
    expected_id: u64,
    start: std::time::Instant,
    cut: Duration,
) -> io::Result<Value> {
    while let Some(line) = crate::jobs::launch::recv_line(rx, start, cut)? {
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v.get("id").and_then(Value::as_u64) != Some(expected_id) {
            continue;
        }
        if v.get("error").is_some_and(|e| !e.is_null()) {
            let code = v.pointer("/error/code").and_then(Value::as_i64);
            return Err(io::Error::other(format!("vibe-app-server RPC {expected_id} failed ({code:?})")));
        }
        return Ok(v);
    }
    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "vibe-app-server closed before answering"))
}
