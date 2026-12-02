//! Codex's app-server stream (fac-389): a walled turn's notifications, read as its exec stream is. The reply is the
//! turn's last agent message. New model output confirms the preceding delivered messages.

use mork_types::seen::DetailKind;
use serde_json::Value;

use super::{StreamState, codex, turn};

/// Reads the next complete line of the app-server stream into the turn state.
pub fn read_line(st: &mut StreamState, line: &str) {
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
        Some("turn/completed") => completed(st, params.get("turn").unwrap_or(&Value::Null)),
        Some("error") if will_retry(params) => retry(st, params, ev.get("emittedAtMs").and_then(Value::as_i64)),
        Some("error") => failed(st, codex::error_words(params)),
        Some(_) => {}
        None => answered(st, &ev),
    }
}

pub(super) fn will_retry(params: &Value) -> bool {
    params.get("willRetry").and_then(Value::as_bool) == Some(true)
}

fn retry(st: &mut StreamState, params: &Value, emitted_at: Option<i64>) {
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
    let key = match emitted_at {
        Some(at) => format!("retry\0emitted\0{at}\0{words}"),
        None => {
            st.unstamped_retries += 1;
            format!("retry\0line\0{}", st.unstamped_retries)
        }
    };
    turn::detail(st, &key, None, DetailKind::Text, words);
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
        _ => Err(t.get("error").map_or_else(|| "codex failed".into(), codex::error_words)),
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
    fn identical_retry_notices_survive_successive_emissions() {
        let mut st = StreamState::default();
        let retry = |at| {
            json!({"method": "error", "emittedAtMs": at, "params": {
                "willRetry": true, "error": {"message": "Reconnecting... waiting for network"}
            }})
            .to_string()
        };
        for at in [1_000, 1_000, 6_000] {
            read_line(&mut st, &retry(at));
        }

        let view = turn::turn_of(&st, &Default::default());
        assert_eq!(view.after.len(), 2);
        assert_eq!(view.after[0].text, view.after[1].text);
        assert_ne!(view.after[0].id, view.after[1].id);
    }

    #[test]
    fn unstamped_retry_notices_keep_stream_order() {
        let mut st = StreamState::default();
        let retry = r#"{"method":"error","params":{"willRetry":true,"error":{"message":"Reconnecting... 2/5"}}}"#;
        read_line(&mut st, retry);
        read_line(&mut st, retry);

        let view = turn::turn_of(&st, &Default::default());
        assert_eq!(view.after.len(), 2);
        assert_eq!(view.after[0].text, view.after[1].text);
        assert_ne!(view.after[0].id, view.after[1].id);
    }

    #[test]
    fn retry_notices_follow_the_root_turn() {
        let mut st = StreamState::default();
        let emit = |st: &mut StreamState, method, params| {
            read_line(st, &json!({"method": method, "params": params}).to_string());
        };
        read_line(&mut st, r#"{"id":2,"result":{"thread":{"id":"root"}}}"#);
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
