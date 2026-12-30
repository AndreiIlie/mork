// What `vibe-app-server` must show before it is given a turn's task: OIDC sign-in, the session, its model and its effort.

use mork_types::config::{Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH};
use serde_json::{Value, json};

/// The notification of a changed model or effort. Vibe leaves it out when a new session finds a cached model list.
pub(crate) const UPDATED: &str = "runtime/updated";

const CHOICE_ID: u64 = 5;
const READY_ID: u64 = 6;
// Each read has the next number, all below the steers'.
const FIRST_READ_ID: u64 = 10;
const MOST_READS: u64 = 10;

/// Expected session identity and pins verified before any `turn/start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub session: String,
    pub model: String,
    pub effort: Effort,
}

impl Expected {
    // `actual` may be the id that Vibe resolves `mistral-5-flash` to.
    fn model(&self, actual: &str) -> Result<(), String> {
        if actual == self.model || (self.model == MISTRAL_5_FLASH && actual == MISTRAL_5_0_FLASH) {
            return Ok(());
        }
        Err(format!("vibe model mismatch: expected `{}`, got `{actual}`", self.model))
    }

    fn effort(&self, actual: &str) -> Result<(), String> {
        if actual == self.effort.as_str() {
            return Ok(());
        }
        Err(format!("vibe effort mismatch: expected `{}`, got `{actual}`", self.effort.as_str()))
    }

    fn is_session(&self, id: &str) -> bool {
        self.session.is_empty() || id.eq_ignore_ascii_case(&self.session)
    }
}

pub(crate) fn rpc_error(ev: &Value) -> Option<String> {
    let err = ev.get("error").filter(|e| !e.is_null())?;
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("vibe RPC error");
    Some(msg.to_owned())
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

/// The ID of the session that `session/start` or `session/resume` opened. A model or effort it names must be the expected
/// one; one it leaves out is still to be confirmed.
pub fn opened(expected: &Expected, ev: &Value) -> Result<String, String> {
    if let Some(err) = rpc_error(ev) {
        return Err(format!("vibe session open failed: {err}"));
    }
    let session = ev.pointer("/result/state/session").ok_or("vibe session response omitted state.session")?;
    let text = |name: &str| session.get(name).and_then(Value::as_str).filter(|s| !s.is_empty());
    let id = text("id").ok_or("vibe session response omitted session id")?;
    if !expected.is_session(id) {
        return Err(format!("vibe session id mismatch: expected `{}`, got `{id}`", expected.session));
    }
    text("model").map_or(Ok(()), |m| expected.model(m))?;
    text("reasoningEffort").map_or(Ok(()), |e| expected.effort(e))?;
    if session.pointer("/status/type").and_then(Value::as_str) == Some("archived") {
        return Err("vibe session is archived".into());
    }
    if session.get("readOnlyReason").is_some_and(|v| !v.is_null()) {
        return Err("vibe session is read-only".into());
    }
    Ok(id.to_owned())
}

/// What [`Confirming`] makes of a line of the session's.
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    Wait,
    Ask(String),
    Confirmed(String),
    Refused(String),
}

/// Asks an open session which model and effort it runs, one request at a time. Request ids follow from the stream's order
/// alone, so a second reader of the same lines comes to the same steps.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Confirming {
    session: String,
    awaited: Option<u64>,
    reads: u64,
    corrected: bool,
    // The session told of a change while a read was under way, whose answer may be older.
    cued: bool,
    mismatch: Option<String>,
}

impl Confirming {
    /// Begins with the open session `session`, and gives the first request.
    pub fn start(session: &str) -> (Self, String) {
        let begun = Self {
            session: session.to_owned(),
            awaited: Some(READY_ID),
            reads: 0,
            corrected: false,
            cued: false,
            mismatch: None,
        };
        let params = json!({"sessionId": session, "modelCatalog": true});
        (begun, request(READY_ID, "session/ready/wait", &params))
    }

    /// Takes a reply. One that isn't to the request now under way changes nothing.
    pub fn reply(&mut self, expected: &Expected, ev: &Value) -> Step {
        let id = ev.get("id").and_then(Value::as_u64);
        if id.is_none() || id != self.awaited {
            return Step::Wait;
        }
        self.awaited = None;
        match id {
            Some(READY_ID) => match ready(ev) {
                Ok(()) => self.read(),
                Err(why) => Step::Refused(why),
            },
            // Whatever it answers, the session itself says next what it runs.
            Some(CHOICE_ID) => self.read(),
            _ => match self.shown(ev) {
                Err(why) => Step::Refused(why),
                Ok((model, effort)) => match expected.model(model).and_then(|()| expected.effort(effort)) {
                    Ok(()) => Step::Confirmed(model.to_owned()),
                    Err(why) => self.differs(expected, why),
                },
            },
        }
    }

    /// Takes the `params` of [`UPDATED`]: they confirm nothing, and only prompt another read after a correction.
    pub fn updated(&mut self, params: &Value) -> Step {
        let own = params.get("sessionId").and_then(Value::as_str).is_some_and(|id| self.is_session(id));
        if !own || !self.corrected {
            return Step::Wait;
        }
        if self.awaited.is_some() {
            self.cued = true;
            return Step::Wait;
        }
        self.read()
    }

    /// How the model or effort last read differs from the expected one.
    pub fn mismatch(&self) -> Option<&str> {
        self.mismatch.as_deref()
    }

    fn is_session(&self, id: &str) -> bool {
        id.eq_ignore_ascii_case(&self.session)
    }

    fn read(&mut self) -> Step {
        if self.reads == MOST_READS {
            return Step::Wait;
        }
        let id = FIRST_READ_ID + self.reads;
        (self.awaited, self.cued) = (Some(id), false);
        self.reads += 1;
        Step::Ask(request(id, "runtime/read", &json!({"sessionId": self.session})))
    }

    fn differs(&mut self, expected: &Expected, why: String) -> Step {
        self.mismatch = Some(why);
        if self.corrected {
            return if self.cued { self.read() } else { Step::Wait };
        }
        // A resumed session loses its choice when Vibe had no list of the account's models: it is asked for again, once.
        (self.corrected, self.awaited) = (true, Some(CHOICE_ID));
        let params = json!({
            "sessionId": self.session,
            "modelAlias": expected.model,
            "reasoningEffort": expected.effort.as_str(),
            "sessionOnly": true,
        });
        Step::Ask(request(CHOICE_ID, "config/model/write", &params))
    }

    // The model and effort that a reply to `runtime/read` names for this session. The runtime itself names no session.
    fn shown<'a>(&self, ev: &'a Value) -> Result<(&'a str, &'a str), String> {
        ready(ev)?;
        let text = |at: &str| ev.pointer(at).and_then(Value::as_str).filter(|s| !s.is_empty());
        let id = text("/result/sessionLog/sessionId").ok_or("vibe runtime response omitted session id")?;
        if !self.is_session(id) {
            return Err(format!("vibe runtime session mismatch: expected `{}`, got `{id}`", self.session));
        }
        let model = text("/result/runtime/config/activeModel/name").ok_or("vibe runtime response omitted model")?;
        let effort =
            text("/result/runtime/config/activeModel/thinking").ok_or("vibe runtime response omitted effort")?;
        Ok((model, effort))
    }
}

fn ready(ev: &Value) -> Result<(), String> {
    if let Some(err) = rpc_error(ev) {
        return Err(format!("vibe session readiness or runtime failed: {err}"));
    }
    match ev.pointer("/result/ready").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        _ => Err("vibe session didn't become ready".into()),
    }
}

fn request(id: u64, method: &str, params: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}
