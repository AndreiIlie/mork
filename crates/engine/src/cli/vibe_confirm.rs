// What `vibe-app-server` must show before it is given a turn's task: OIDC sign-in, the session, its model and its effort.

use mork_types::config::{Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH};
use serde_json::{Value, json};

/// The notification that names an open session's model and effort. `session/start` answers both as null, and
/// `session/updated` names them only once a turn has started.
pub(crate) const UPDATED: &str = "runtime/updated";

const CHOICE_ID: u64 = 5;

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

/// The model that [`UPDATED`]'s `params` confirm with the effort; none when they are of another session or name neither.
pub fn confirmed(expected: &Expected, params: &Value) -> Option<Result<String, String>> {
    params.get("sessionId").and_then(Value::as_str).filter(|id| expected.is_session(id))?;
    let active = params.pointer("/runtime/config/activeModel")?;
    let model = active.get("name").and_then(Value::as_str)?;
    let effort = active.get("thinking").and_then(Value::as_str)?;
    Some(expected.model(model).and_then(|()| expected.effort(effort)).map(|()| model.to_owned()))
}

/// Asks the open session that `params` are of for the expected model and effort, and leaves the user's default as it is.
pub fn choice(expected: &Expected, params: &Value) -> String {
    let params = json!({
        "sessionId": params.get("sessionId"),
        "modelAlias": expected.model,
        "reasoningEffort": expected.effort.as_str(),
        "sessionOnly": true,
    });
    json!({"jsonrpc": "2.0", "id": CHOICE_ID, "method": "config/model/write", "params": params}).to_string()
}
