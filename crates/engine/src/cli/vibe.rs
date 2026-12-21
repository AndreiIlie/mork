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

#[cfg(test)]
mod tests {
    use super::*;

    fn params<'a>(session: Option<&'a str>, new_session: Option<&'a str>, web: bool) -> StartParams<'a> {
        StartParams {
            session,
            new_session,
            cwd: "/work/factory",
            images: &[],
            model: MISTRAL_5_FLASH,
            effort: Effort::Max,
            web,
            style: None,
        }
    }

    #[test]
    fn fresh_session_verifies_oidc_model_and_max_before_turn_start() {
        let sid = "11111111-1111-4111-8111-111111111111";
        let (mut d, open) = Vibe::start(params(None, Some(sid), false), "Hello", Some(json!({"type": "object"})));
        assert_eq!(open.len(), 1);
        let init_req: Value = serde_json::from_str(&open[0]).unwrap();
        assert_eq!(init_req["method"], "initialize");
        assert_eq!(init_req["params"]["clientInfo"]["entrypoint"], "cli");

        let step2 = d.output(&json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}));
        assert_eq!(step2.len(), 2);
        assert_eq!(step2[0], r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
        let start_req: Value = serde_json::from_str(&step2[1]).unwrap();
        assert_eq!(start_req["method"], "session/start");
        assert_eq!(start_req["params"]["sessionOnly"], true);
        assert_eq!(start_req["params"]["model"], MISTRAL_5_FLASH);
        assert_eq!(start_req["params"]["reasoningEffort"], "max");
        assert!(start_req["params"].get("firstTurn").is_none());
        let disabled = start_req["params"]["agentConfig"]["disabledTools"].as_array().unwrap();
        assert!(disabled.contains(&json!("task")));
        assert!(disabled.contains(&json!("ask_user_question")));
        assert!(disabled.contains(&json!("web_search")));

        let step3 = d.output(&json!({
            "id": OPEN_ID,
            "result": {"state": {"session": {
                "id": sid, "model": MISTRAL_5_0_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}
            }}}
        }));
        assert_eq!(step3.len(), 1);
        let turn_req: Value = serde_json::from_str(&step3[0]).unwrap();
        assert_eq!(turn_req["method"], "turn/start");
        assert_eq!(turn_req["params"]["sessionId"], sid);
        assert!(turn_req["params"]["message"][0]["text"].as_str().unwrap().contains("Hello"));
        assert!(turn_req["params"]["message"][0]["text"].as_str().unwrap().contains("\"type\":\"object\""));
        assert!(!d.done());
    }

    #[test]
    fn failed_init_emits_nothing_and_does_not_open_session() {
        let sid = "77777777-7777-4777-8777-777777777777";
        let bad_inits = [
            json!({"id": INIT_ID, "result": {"cliAuthMechanism": "api_key"}}),
            json!({"id": INIT_ID, "result": {}}),
            json!({"id": INIT_ID}),
            json!({"id": INIT_ID, "error": {"code": -32000, "message": "raw-init-secret"}}),
        ];
        for (session, new_session) in [(None, Some(sid)), (Some(sid), None)] {
            for bad in &bad_inits {
                let (mut d, open) = Vibe::start(params(session, new_session, false), "Hi", None);
                assert_eq!(open.len(), 1);
                assert!(d.output(bad).is_empty(), "must emit nothing after failed initialize: {bad}");
                assert!(d.done());
            }
        }
    }

    #[test]
    fn fails_closed_without_turn_start_on_missing_or_wrong_effort_model_or_id() {
        let sid = "22222222-2222-4222-8222-222222222222";
        for bad in [
            json!({"id": sid, "model": MISTRAL_5_FLASH, "reasoningEffort": null, "status": {"type": "idle"}}),
            json!({"id": sid, "model": MISTRAL_5_FLASH, "status": {"type": "idle"}}),
            json!({"id": sid, "model": MISTRAL_5_FLASH, "reasoningEffort": "high", "status": {"type": "idle"}}),
            json!({"id": sid, "model": "mistral-large-4-0", "reasoningEffort": "max", "status": {"type": "idle"}}),
            json!({"id": "33333333-3333-4333-8333-333333333333", "model": MISTRAL_5_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}}),
        ] {
            let (mut d, open) = Vibe::start(params(Some(sid), None, true), "Resume", None);
            assert_eq!(open.len(), 1);
            assert_eq!(serde_json::from_str::<Value>(&open[0]).unwrap()["method"], "initialize");
            let step2 = d.output(&json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}));
            assert_eq!(step2.len(), 2);
            assert_eq!(step2[0], r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
            let resume_req: Value = serde_json::from_str(&step2[1]).unwrap();
            assert_eq!(resume_req["method"], "session/resume");
            assert_eq!(resume_req["params"]["interruptLeftTurn"], true);
            let disabled = resume_req["params"]["agentConfig"]["disabledTools"].as_array().unwrap();
            assert!(!disabled.contains(&json!("web_search")));
            let step3 = d.output(&json!({"id": OPEN_ID, "result": {"state": {"session": bad}}}));
            assert!(step3.is_empty(), "must never send turn/start on bad session: {bad}");
            assert!(d.done());
        }
    }

    #[test]
    fn steers_interrupts_compaction_and_refuses_server_requests() {
        let sid = "44444444-4444-4444-8444-444444444444";
        let sid2 = "55555555-5555-4555-8555-555555555555";
        let (mut d, _) = Vibe::start(params(None, Some(sid), false), "Go", None);
        d.output(&json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}));
        d.output(&json!({"id": OPEN_ID, "result": {"state": {"session": {
            "id": sid, "model": MISTRAL_5_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}
        }}}}));
        d.output(&json!({"id": TURN_ID, "result": {"turn": {"id": "t1"}}}));
        assert!(d.can_steer());

        let cb = d.output(&json!({"id": 7, "method": "callback/call", "params": {}}));
        assert_eq!(serde_json::from_str::<Value>(&cb[0]).unwrap()["error"]["code"], -32601);

        d.output(&json!({"method": "turn/retrying", "params": {"sessionId": sid, "category": "rate_limited", "detail": "429"}}));
        assert!(!d.can_steer());
        d.output(&json!({"method": "history/entryAdded", "params": {"sessionId": sid, "entry": {"type": "reasoning", "id": "r1"}}}));
        assert!(d.can_steer());

        d.output(&json!({"method": "session/compacted", "params": {"oldSessionId": sid, "sessionId": sid2}}));
        d.deliver(Delivery { uuid: "u1".into(), text: "update".into(), images: vec![] });
        let steer: Value = serde_json::from_str(&d.steer().unwrap()).unwrap();
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!(steer["params"]["sessionId"], sid2);
        assert_eq!(steer["params"]["expectedTurnId"], "t1");
        assert_eq!(steer["params"]["deliveryId"], "u1");

        let intr: Value = serde_json::from_str(&d.interrupt().unwrap()).unwrap();
        assert_eq!(intr["method"], "turn/interrupt");
        assert_eq!(intr["params"]["sessionId"], sid2);
        assert!(d.interrupt().is_none());

        let seat = Seat {
            name: "echo".into(),
            cli: Cli::Vibe,
            account: None,
            model: MISTRAL_5_FLASH.into(),
            effort: Effort::Max,
            label: "Mistral 5 Flash".into(),
            tools: None,
            web: false,
            credentials: None,
            env: Default::default(),
            advisor: None,
            wall: mork_types::config::Wall::Full,
        };
        assert!(walled(&seat, WallMode::None).unwrap_err().contains("walled alone"));
        assert!(walled(&seat, WallMode::Full).is_ok());
    }

    #[test]
    fn account_exchange_checks_oidc_and_session_id() {
        let sid = "66666666-6666-4666-8666-666666666666";
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}).to_string()).unwrap();
        tx.send(json!({"id": OPEN_ID, "result": {"state": {"session": {"id": sid}}}}).to_string()).unwrap();
        tx.send(json!({"id": TURN_ID, "result": {"account": {"status": "ready"}}}).to_string()).unwrap();
        let mut sent = Vec::new();
        let res = account_exchange(&mut sent, &rx, sid, "/tmp/login", Duration::from_secs(2)).unwrap();
        assert_eq!(res["account"]["status"], "ready");
        let raw = String::from_utf8(sent).unwrap();
        let raw_lines: Vec<&str> = raw.lines().collect();
        assert_eq!(raw_lines.len(), 4);
        assert_eq!(raw_lines[1], r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
        let lines: Vec<Value> = raw_lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["method"], "initialize");
        assert_eq!(lines[2]["method"], "session/start");
        assert_eq!(lines[3]["method"], "account/read");

        for bad_init in [
            json!({"id": INIT_ID, "result": {"cliAuthMechanism": "api_key"}}),
            json!({"id": INIT_ID, "result": {}}),
            json!({"id": INIT_ID}),
        ] {
            let (tx_bad, rx_bad) = std::sync::mpsc::channel();
            tx_bad.send(bad_init.to_string()).unwrap();
            let mut sent_bad = Vec::new();
            assert!(account_exchange(&mut sent_bad, &rx_bad, sid, "/tmp/login", Duration::from_secs(2)).is_err());
            let bad_raw = String::from_utf8(sent_bad).unwrap();
            assert_eq!(bad_raw.lines().count(), 1, "must emit only initialize on bad init: {bad_init}");
            assert!(!bad_raw.contains("initialized") && !bad_raw.contains("session/start"));
        }

        // Mismatched session ID fails closed before sending account/read.
        let (tx2, rx2) = std::sync::mpsc::channel();
        tx2.send(json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}).to_string()).unwrap();
        tx2.send(json!({"id": OPEN_ID, "result": {"state": {"session": {"id": "other"}}}}).to_string()).unwrap();
        let mut sent2 = Vec::new();
        assert!(account_exchange(&mut sent2, &rx2, sid, "/tmp/login", Duration::from_secs(2)).is_err());
        assert!(!String::from_utf8(sent2).unwrap().contains("account/read"));

        // RPC errors on billing handshakes retain only the numeric code, never raw error.message text.
        for (fail_at, prior) in [
            (INIT_ID, vec![]),
            (OPEN_ID, vec![json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}})]),
            (
                TURN_ID,
                vec![
                    json!({"id": INIT_ID, "result": {"cliAuthMechanism": "oidc"}}),
                    json!({"id": OPEN_ID, "result": {"state": {"session": {"id": sid}}}}),
                ],
            ),
        ] {
            let (tx3, rx3) = std::sync::mpsc::channel();
            for msg in prior {
                tx3.send(msg.to_string()).unwrap();
            }
            tx3.send(
                json!({"id": fail_at, "error": {"code": -32000, "message": "raw-account-payload@example.invalid"}})
                    .to_string(),
            )
            .unwrap();
            let mut sent3 = Vec::new();
            let err =
                account_exchange(&mut sent3, &rx3, sid, "/tmp/login", Duration::from_secs(2)).unwrap_err().to_string();
            assert_eq!(err, format!("vibe-app-server RPC {fail_at} failed (Some(-32000))"));
            assert!(!err.contains("raw-account-payload"));
            if fail_at == INIT_ID {
                let raw3 = String::from_utf8(sent3).unwrap();
                assert_eq!(raw3.lines().count(), 1);
                assert!(!raw3.contains("initialized") && !raw3.contains("session/start"));
            }
        }
    }
}
