//! Codex's app-server stream (fac-389): a walled turn's notifications, read as its exec stream is. The reply is the
//! turn's last agent message. New model output confirms the preceding delivered messages.

use mork_types::seen::{DetailKind, StepStatus};
use serde_json::Value;

use super::{StreamState, codex, turn};

/// Reads a complete app-server line with its absolute ending byte position in the saved stream.
pub fn read_line(st: &mut StreamState, line: &str, end: u64) {
    let Ok(ev) = serde_json::from_str::<Value>(line) else { return };
    let params = ev.get("params").unwrap_or(&Value::Null);
    if ev.get("method").and_then(Value::as_str) == Some("thread/tokenUsage/updated") {
        super::usage::codex_app_server(st, params);
        return;
    }
    // A child's usage belongs to this seat; its reply and lifecycle remain its own (fac-526).
    if let (Some(root), Some(thread)) = (&st.thread, params.get("threadId").and_then(Value::as_str))
        && root != thread
    {
        return;
    }
    let method = ev.get("method").and_then(Value::as_str);
    if ev.get("id").is_none()
        && let Some(method) = method
    {
        progress(st, method, params);
    }
    match method {
        Some("turn/started") => turn::started(st),
        Some("item/started") => item(st, params, false),
        Some("item/completed") => item(st, params, true),
        Some("turn/plan/updated") => plan(st, params),
        Some("turn/completed") => completed(st, params.get("turn").unwrap_or(&Value::Null)),
        Some("error") if will_retry(params) => retry(st, params, end),
        Some("error") => {
            refused(st, params.get("error"));
            failed(st, codex::error_words(params));
        }
        Some(_) => {}
        None => answered(st, &ev),
    }
}

pub(super) fn will_retry(params: &Value) -> bool {
    params.get("willRetry").and_then(Value::as_bool) == Some(true)
}

fn retry(st: &mut StreamState, params: &Value, end: u64) {
    if st.result.is_some() {
        return;
    }
    let message = codex::error_words(params);
    let details = params.pointer("/error/additionalDetails").and_then(Value::as_str).map(str::trim);
    let words = match details.filter(|d| !d.is_empty() && !message.contains(d)) {
        Some(details) => format!("{message} · {details}"),
        None => message,
    };
    let words = words.trim();
    // The byte position survives a tail read and distinguishes separate notifications with the same timestamp.
    turn::detail(st, &format!("retry\0{end}"), None, DetailKind::Text, words);
    st.retry = Some(turn::cut_to(words, turn::DETAIL_MAX).0);
}

// The thread's opening answers with its id; a refused thread or turn ends it.
fn answered(st: &mut StreamState, ev: &Value) {
    let id = ev.get("id").and_then(Value::as_u64);
    if !matches!(id, Some(2 | 3)) {
        return;
    }
    if ev.get("error").is_some() {
        failed(st, codex::error_words(ev));
        return;
    }
    // The thread's model keys the context window its usage reports (fac-874).
    if let Some(m) = ev.pointer("/result/model").and_then(Value::as_str) {
        st.model = Some(m.to_owned());
    }
    if let Some(t) = ev.pointer("/result/thread/id").and_then(Value::as_str) {
        st.session_started = true;
        turn::started(st);
        st.thread = Some(t.to_owned());
    }
}

// The plan's update says the whole list, its statuses camelCase; one it doesn't know is still to come.
fn plan(st: &mut StreamState, params: &Value) {
    let Some(steps) = params.get("plan").and_then(Value::as_array) else { return };
    let status = |s: &Value| match s.get("status").and_then(Value::as_str) {
        Some("inProgress") => StepStatus::InProgress,
        Some("completed") => StepStatus::Completed,
        _ => StepStatus::Pending,
    };
    turn::replace_list(st, steps.iter().map(|s| (s.get("step").and_then(Value::as_str).unwrap_or(""), status(s))));
}

// Codex sets these codes from the provider's refusal code, never from its words (fac-827).
const REFUSALS: [&str; 3] = ["cyberPolicy", "bioPolicy", "misalignmentPolicyViolation"];

fn refused(st: &mut StreamState, error: Option<&Value>) {
    let code = error.and_then(|e| e.get("codexErrorInfo")).and_then(Value::as_str);
    st.policy_refused |= code.is_some_and(|c| REFUSALS.contains(&c));
}

fn failed(st: &mut StreamState, words: String) {
    turn::finished(st);
    if !matches!(st.result, Some(Err(_))) {
        st.result = Some(Err(words));
    }
}

fn completed(st: &mut StreamState, t: &Value) {
    if st.result.is_some() {
        return;
    }
    turn::finished(st);
    st.result = Some(match t.get("status").and_then(Value::as_str) {
        Some("completed") => match &st.last_text {
            None => Err("codex wrote no last message".into()),
            Some(text) => Ok(serde_json::from_str(text)
                .unwrap_or_else(|e| Value::String(format!("codex's last message isn't JSON: {e}")))),
        },
        Some("interrupted") => Err("codex's turn was interrupted".into()),
        _ => {
            refused(st, t.get("error"));
            Err(t.get("error").map_or_else(|| "codex failed".into(), codex::error_words))
        }
    });
    if !matches!(st.result, Some(Ok(_))) {
        st.taken.clear();
    }
}

// As the exec stream's items, named in camelCase; a delivered message's own item says it reached the turn.
const TOOL_ITEMS: [&str; 6] =
    ["commandExecution", "fileChange", "webSearch", "mcpToolCall", "dynamicToolCall", "collabAgentToolCall"];

fn model_item(kind: &str) -> bool {
    matches!(kind, "agentMessage" | "reasoning" | "sleep" | "imageView" | "imageGeneration")
        || TOOL_ITEMS.contains(&kind)
}

// A completion of earlier work can arrive during a retry; fresh streamed output can end the wait.
pub(super) fn model_progress<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    let id = match method {
        "item/started" if params.pointer("/item/type").and_then(Value::as_str).is_some_and(model_item) => {
            params.pointer("/item/id").and_then(Value::as_str)
        }
        "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta"
            if params.get("delta").and_then(Value::as_str).is_some_and(|delta| !delta.is_empty()) =>
        {
            params.get("itemId").and_then(Value::as_str)
        }
        _ => None,
    };
    id.filter(|id| !id.is_empty())
}

fn progress(st: &mut StreamState, method: &str, params: &Value) {
    if st.result.is_none()
        && let Some(id) = model_progress(method, params)
    {
        st.retry = None;
        acknowledge(st, id);
    }
}

fn acknowledge(st: &mut StreamState, id: &str) {
    if st.result.is_none() && !id.is_empty() && st.codex_output.insert(id.to_owned()) {
        st.answered = true;
        st.taken.append(&mut st.staged);
    }
}

fn item(st: &mut StreamState, params: &Value, completed: bool) {
    let Some(it) = params.get("item") else { return };
    let field = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("");
    let kind = field("type");
    // Only the turn's model writes these items in its own thread (fac-620); a compaction counts once it completed.
    st.answered |= model_item(kind);
    st.compacted |= completed && kind == "contextCompaction";
    if completed && model_item(kind) {
        acknowledge(st, field("id"));
    }
    match kind {
        "userMessage" => {
            if let Some(id) = it.get("clientId").and_then(Value::as_str)
                && st.result.is_none()
                && !st.staged.iter().chain(&st.taken).any(|s| s == id)
            {
                st.staged.push(id.to_owned());
                let step = st.steps.iter().filter(|s| s.thread.is_none()).count();
                st.read_at.entry(id.to_owned()).or_insert(step);
            }
        }
        "agentMessage" if completed => {
            let text = field("text").trim();
            st.last_text = Some(text.to_owned());
            if serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object()) {
                return;
            }
            turn::detail(st, &format!("{}\0text\0{text}", field("id")), None, DetailKind::Text, text);
            codex::commentary(st, text.lines().next().unwrap_or("").trim());
        }
        "reasoning" if completed => {
            let parts = ["summary", "content"].into_iter().filter_map(|k| it.get(k).and_then(Value::as_array));
            let text: Vec<&str> = parts.flatten().filter_map(Value::as_str).collect();
            let text = text.join("\n");
            turn::detail(st, &format!("{}\0thinking\0{text}", field("id")), None, DetailKind::Thinking, &text);
            if let Some(title) = text.split("**").nth(1).filter(|t| !t.trim().is_empty()) {
                codex::commentary(st, title.trim());
            }
        }
        t if TOOL_ITEMS.contains(&t) => codex::tool_item(st, it, completed),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn retry_notices_follow_the_root_turn() {
        let mut st = StreamState::default();
        let opened = r#"{"id":2,"result":{"thread":{"id":"root"}}}"#;
        let mut end = opened.len() as u64 + 1;
        read_line(&mut st, opened, end);
        let mut emit = |st: &mut StreamState, method, params| {
            let line = json!({"method": method, "params": params}).to_string();
            end += line.len() as u64 + 1;
            read_line(st, &line, end);
        };
        for reason in ["Reconnecting... 2/5", "Reconnecting... 3/5"] {
            emit(
                &mut st,
                "error",
                json!({"threadId": "root", "willRetry": true, "error": {
                    "message": reason, "additionalDetails": "Selected model is at capacity."
                }}),
            );
        }
        emit(
            &mut st,
            "item/started",
            json!({"threadId": "child", "item": {"type": "reasoning", "id": "child-output"}}),
        );
        assert!(st.result.is_none());
        assert!(st.steps.is_empty());
        let view = turn::turn_of(&st, &Default::default());
        assert_eq!(view.retry.as_deref(), Some("Reconnecting... 3/5 · Selected model is at capacity."));
        assert_eq!(view.after.len(), 2);
        assert!(view.after[0].text.starts_with("Reconnecting... 2/5"));

        emit(
            &mut st,
            "item/reasoning/summaryTextDelta",
            json!({"threadId": "root", "itemId": "root-output", "delta": "Working again"}),
        );
        assert_eq!(turn::turn_of(&st, &Default::default()).retry, None);

        emit(&mut st, "error", json!({"threadId": "root", "willRetry": true, "error": {"message": "Disconnected"}}));
        emit(
            &mut st,
            "error",
            json!({"threadId": "root", "willRetry": false, "error": {"message": "Retries exhausted"}}),
        );
        assert_eq!(st.result, Some(Err("Retries exhausted".into())));
        assert_eq!(turn::turn_of(&st, &Default::default()).retry, None);
    }
}
