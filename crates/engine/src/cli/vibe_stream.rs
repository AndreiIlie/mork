//! Vibe app-server NDJSON stream parser: verifies initialize/open responses, applies JSON Patch updates to
//! history entries, projects tool steps/details/usage/compaction, and maps final reply and error codes.

use std::collections::{BTreeMap, BTreeSet};

use mork_types::cost::Tokens;
use mork_types::seen::{DetailKind, StepStatus};
use serde_json::Value;

use super::vibe::{self, Expected, INIT_ID, OPEN_ID, TURN_ID};
use super::{ContextReport, StreamState, claude, codex, command, turn};

/// Per-stream Vibe projection state kept inside `StreamState`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VibeState {
    pub expected: Option<Expected>,
    init_ok: bool,
    entries: BTreeMap<String, Value>,
    model_outputs: BTreeSet<String>,
    last_assistant: Option<String>,
}

/// Reads one complete `vibe-app-server` NDJSON line at its ending byte offset.
pub fn read_line(st: &mut StreamState, line: &str, end: u64) {
    let Ok(ev) = serde_json::from_str::<Value>(line) else { return };
    if let Some(method) = ev.get("method").and_then(Value::as_str) {
        if ev.get("id").is_none() {
            notification(st, method, ev.get("params").unwrap_or(&Value::Null), end);
        }
        return;
    }
    response(st, &ev);
}

fn response(st: &mut StreamState, ev: &Value) {
    match ev.get("id").and_then(Value::as_u64) {
        Some(INIT_ID) => match vibe::verify_init(ev) {
            Ok(()) => st.vibe.init_ok = true,
            Err(words) => failed(st, words),
        },
        Some(OPEN_ID) => on_open(st, ev),
        Some(TURN_ID) if vibe::rpc_error(ev).is_some() => {
            error_flags(st, ev.get("error"));
            failed(st, vibe::rpc_error(ev).unwrap_or_else(|| "vibe turn/start failed".into()));
        }
        _ => {}
    }
}

fn on_open(st: &mut StreamState, ev: &Value) {
    if !st.vibe.init_ok {
        failed(st, "vibe session opened without verified OIDC initialize".into());
        return;
    }
    let Some(expected) = st.vibe.expected.clone() else {
        failed(st, "vibe stream has no expected session specification".into());
        return;
    };
    match vibe::verify_session(&expected, ev) {
        Ok((sid, model)) => {
            st.session_started = true;
            turn::started(st);
            st.thread = Some(sid);
            st.model = Some(model);
        }
        Err(words) => {
            error_flags(st, ev.get("error"));
            failed(st, words);
        }
    }
}

fn notification(st: &mut StreamState, method: &str, params: &Value, end: u64) {
    if method == "session/compacted" {
        on_compacted(st, params);
        return;
    }
    if let (Some(root), Some(sid)) = (st.thread.as_deref(), params.get("sessionId").and_then(Value::as_str))
        && root != sid
    {
        return;
    }
    match method {
        "turn/started" => turn::started(st),
        "turn/steered" => on_steered(st, params),
        "history/entryAdded" => on_entry_added(st, params),
        "history/entryUpdated" => on_entry_updated(st, params),
        "session/statsUpdated" => on_stats(st, params),
        "turn/retrying" => on_retrying(st, params, end),
        "error" => {
            let err = params.get("error");
            error_flags(st, err);
            failed(st, error_message(err, "vibe server error"));
        }
        "turn/completed" => on_completed(st, params.get("turn").unwrap_or(&Value::Null)),
        _ => {}
    }
}

fn on_compacted(st: &mut StreamState, params: &Value) {
    let old = params.get("oldSessionId").and_then(Value::as_str);
    let new_id = params.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty());
    if let Some(new_id) = new_id
        && st.thread.as_deref().is_none_or(|cur| Some(cur) == old)
    {
        st.compacted = true;
        st.thread = Some(new_id.to_owned());
    }
}

fn on_steered(st: &mut StreamState, params: &Value) {
    let Some(id) = params.get("deliveryId").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
    if st.result.is_none() && !st.staged.iter().chain(&st.taken).any(|s| s == id) {
        st.staged.push(id.to_owned());
        let step = st.steps.iter().filter(|s| s.thread.is_none()).count();
        st.read_at.entry(id.to_owned()).or_insert(step);
    }
}

fn on_entry_added(st: &mut StreamState, params: &Value) {
    let Some(entry) = params.get("entry") else { return };
    let Some(id) = entry.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
    st.vibe.entries.insert(id.to_owned(), entry.clone());
    project_entry(st, entry);
}

fn on_entry_updated(st: &mut StreamState, params: &Value) {
    let Some(id) = params.get("entryId").and_then(Value::as_str) else { return };
    let Some(ops) = params.get("patch").and_then(Value::as_array) else { return };
    let Some(mut entry) = st.vibe.entries.get(id).cloned() else { return };
    apply_patch(&mut entry, ops);
    st.vibe.entries.insert(id.to_owned(), entry.clone());
    project_entry(st, &entry);
}

fn on_stats(st: &mut StreamState, params: &Value) {
    let Some(stats) = params.get("stats") else { return };
    if let (Some(sid), Some(prompt), Some(completion)) = (
        st.thread.as_deref(),
        stats.get("sessionPromptTokens").and_then(Value::as_u64),
        stats.get("sessionCompletionTokens").and_then(Value::as_u64),
    ) {
        let cached = stats.get("sessionCachedTokens").and_then(Value::as_u64).unwrap_or(0);
        let tokens =
            Tokens { input: prompt.saturating_sub(cached), cache_read: cached, cache_write: 0, output: completion };
        st.token_totals.insert(sid.to_owned(), tokens);
    }
    let window = params.get("contextWindow").and_then(Value::as_u64).filter(|w| *w > 0);
    if let (Some(model), Some(w)) = (&st.model, window) {
        st.windows.insert(model.clone(), w);
    }
    if let Some(used) = stats.get("contextTokens").and_then(Value::as_u64).filter(|u| *u > 0) {
        let win = window.or_else(|| st.model.as_ref().and_then(|m| st.windows.get(m).copied()));
        st.context = Some(ContextReport { used, window: win, model: st.model.clone() });
    }
}

fn on_retrying(st: &mut StreamState, params: &Value, end: u64) {
    if st.result.is_some() {
        return;
    }
    let cat = params.get("category").and_then(Value::as_str).unwrap_or("retrying");
    let detail = params.get("detail").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let words = if detail.is_empty() { cat.to_owned() } else { format!("{cat} · {detail}") };
    turn::detail(st, &format!("retry\0{end}"), None, DetailKind::Text, &words);
    st.retry = Some(turn::cut_to(&words, turn::DETAIL_MAX).0);
}

fn on_completed(st: &mut StreamState, t: &Value) {
    if st.result.is_some() {
        return;
    }
    turn::finished(st);
    st.retry = None;
    st.result = Some(match t.get("status").and_then(Value::as_str) {
        Some("completed") => {
            let answer = t
                .get("finalAnswer")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| st.vibe.last_assistant.clone());
            match answer {
                None => Err("vibe wrote no last message".into()),
                Some(text) => Ok(extract_reply_json(&text)),
            }
        }
        Some("interrupted") => Err("vibe's turn was interrupted".into()),
        _ => {
            let err = t.get("error");
            error_flags(st, err);
            Err(error_message(err, "vibe failed"))
        }
    });
    if !matches!(st.result, Some(Ok(_))) {
        st.taken.clear();
    }
}

fn project_entry(st: &mut StreamState, entry: &Value) {
    let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
    let done = entry.get("generationStatus").and_then(Value::as_str) == Some("completed");
    match kind {
        "effect" => {
            acknowledge(st, id);
            project_effect(st, id, entry);
        }
        "reasoning" => {
            acknowledge(st, id);
            if done {
                project_reasoning(st, id, entry);
            }
        }
        "message" if entry.get("role").and_then(Value::as_str) == Some("assistant") => {
            acknowledge(st, id);
            if done && entry.pointer("/outcome/type").and_then(Value::as_str) != Some("discarded") {
                project_assistant(st, id, entry);
            }
        }
        _ => {}
    }
}

fn acknowledge(st: &mut StreamState, id: &str) {
    if st.result.is_none() && !id.is_empty() {
        st.retry = None;
        if st.vibe.model_outputs.insert(id.to_owned()) {
            st.answered = true;
            st.taken.append(&mut st.staged);
        }
    }
}

fn project_reasoning(st: &mut StreamState, id: &str, entry: &Value) {
    let text = entry.get("text").and_then(Value::as_str).unwrap_or("").trim();
    if !text.is_empty() {
        turn::detail(st, &format!("{id}\0thinking\0{text}"), None, DetailKind::Thinking, text);
    }
    if let Some(first) = entry
        .get("summary")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().filter_map(Value::as_str).find(|s| !s.trim().is_empty()))
    {
        codex::commentary(st, first.trim());
    }
}

fn project_assistant(st: &mut StreamState, id: &str, entry: &Value) {
    let Some(blocks) = entry.get("content").and_then(Value::as_array) else { return };
    let parts: Vec<&str> = blocks
        .iter()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect();
    let text = parts.join("\n\n");
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    st.vibe.last_assistant = Some(trimmed.to_owned());
    if parse_json_object(trimmed).is_some() {
        return;
    }
    turn::detail(st, &format!("{id}\0text\0{trimmed}"), None, DetailKind::Text, trimmed);
    codex::commentary(st, trimmed.lines().next().unwrap_or("").trim());
}

fn project_effect(st: &mut StreamState, id: &str, entry: &Value) {
    if id.is_empty() {
        return;
    }
    let detail = entry.get("detail").unwrap_or(&Value::Null);
    let kind = detail.get("kind").and_then(Value::as_str).unwrap_or("tool");
    let status = entry.pointer("/state/status").and_then(Value::as_str).unwrap_or("");
    if kind == "todo" && status == "completed" {
        project_todos(st, detail);
    }
    let (words, cmd) = effect_words(st, entry, detail, kind);
    let words: String = words.chars().take(100).collect();
    let tool = detail.get("toolName").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(kind);
    match st.steps.iter_mut().find(|s| s.id == id) {
        Some(step) => {
            step.tool = tool.into();
            step.words = words;
            step.command = cmd;
        }
        None => {
            st.doing = None;
            turn::step(st, None, id, tool, words, cmd);
        }
    }
    if matches!(status, "completed" | "failed" | "cancelled" | "skipped") {
        turn::ended(st, id, status != "completed");
    }
}

fn project_todos(st: &mut StreamState, detail: &Value) {
    let Some(items) = detail.pointer("/input/todos").and_then(Value::as_array) else { return };
    let status = |v: &Value| match v.get("status").and_then(Value::as_str) {
        Some("in_progress") => StepStatus::InProgress,
        Some("completed") => StepStatus::Completed,
        Some("cancelled") => StepStatus::Skipped,
        _ => StepStatus::Pending,
    };
    turn::replace_list(st, items.iter().map(|i| (i.get("content").and_then(Value::as_str).unwrap_or(""), status(i))));
}

fn effect_words(
    st: &StreamState,
    entry: &Value,
    detail: &Value,
    kind: &str,
) -> (String, Option<mork_types::seen::CommandView>) {
    let input = detail.get("input").unwrap_or(&Value::Null);
    let field = |k: &str| input.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if kind == "shell"
        && let Some(raw) = field("command")
    {
        return command::display(raw, field("description"), &st.masks);
    }
    let words = match kind {
        "file_read" => field("filePath").map(|p| format!("Read {}", claude::path_words(p, &st.folder, &st.home))),
        "file_edit" => field("filePath").map(|p| format!("Changed {}", claude::path_words(p, &st.folder, &st.home))),
        "file_write" => field("filePath").map(|p| format!("Wrote {}", claude::path_words(p, &st.folder, &st.home))),
        "file_search" => field("pattern").map(|p| format!("Searched for {p}")),
        "web_search" => field("query").map(|q| format!("Searched the web for {q}")),
        "web_fetch" => field("url").map(|u| format!("Fetched {u}")),
        _ => None,
    };
    let fallback = entry
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| detail.get("toolName").and_then(Value::as_str))
        .unwrap_or(kind)
        .to_owned();
    (words.unwrap_or(fallback), None)
}

fn error_flags(st: &mut StreamState, err: Option<&Value>) {
    let Some(err) = err else { return };
    let code = err.get("code").and_then(Value::as_str).unwrap_or("");
    let http = err.pointer("/details/httpStatus").and_then(Value::as_i64);
    if code == "refusal" {
        st.policy_refused = true;
    }
    if code == "usage_limit" || http == Some(402) {
        st.limit_rejected = Some(None);
    }
    if matches!(code, "sign_in_expired" | "invalid_api_key" | "credential_unavailable") || http == Some(401) {
        st.auth_expired = true;
    }
}

fn error_message(err: Option<&Value>, fallback: &str) -> String {
    err.and_then(|e| e.get("message").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn failed(st: &mut StreamState, words: String) {
    turn::finished(st);
    st.retry = None;
    if !matches!(st.result, Some(Err(_))) {
        st.result = Some(Err(words));
    }
}

fn extract_reply_json(text: &str) -> Value {
    if let Some(obj) = parse_json_object(text) {
        return obj;
    }
    Value::String(format!("vibe's last message isn't JSON: {text}"))
}

fn parse_json_object(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.is_object()
    {
        return Some(v);
    }
    let body = trimmed.strip_prefix("```")?.strip_suffix("```")?;
    let (_, rest) = body.split_once('\n')?;
    serde_json::from_str::<Value>(rest.trim()).ok().filter(Value::is_object)
}

fn apply_patch(doc: &mut Value, ops: &[Value]) {
    for op in ops {
        let Some(kind) = op.get("op").and_then(Value::as_str) else { continue };
        let Some(path) = op.get("path").and_then(Value::as_str) else { continue };
        let val = op.get("value").cloned().unwrap_or(Value::Null);
        match kind {
            "add" | "replace" => patch_set(doc, path, val, kind == "add"),
            "append" => patch_append(doc, path, val.as_str().unwrap_or("")),
            "remove" => patch_remove(doc, path),
            "test" if doc.pointer(path) != Some(&val) => return,
            _ => {}
        }
    }
}

fn split_pointer(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix('/')?;
    let (parent, last) = rest.rsplit_once('/').map_or(("", rest), |(p, l)| (p, l));
    let parent_ptr = if parent.is_empty() { String::new() } else { format!("/{parent}") };
    Some((parent_ptr, last.replace("~1", "/").replace("~0", "~")))
}

fn patch_set(doc: &mut Value, path: &str, val: Value, insert: bool) {
    if path.is_empty() {
        *doc = val;
        return;
    }
    let Some((parent, key)) = split_pointer(path) else { return };
    let Some(target) = doc.pointer_mut(&parent) else { return };
    match target {
        Value::Object(map) => {
            map.insert(key, val);
        }
        Value::Array(arr) if key == "-" => arr.push(val),
        Value::Array(arr) => {
            let Ok(idx) = key.parse::<usize>() else { return };
            if insert && idx <= arr.len() {
                arr.insert(idx, val);
            } else if idx < arr.len() {
                arr[idx] = val;
            }
        }
        _ => {}
    }
}

fn patch_append(doc: &mut Value, path: &str, suffix: &str) {
    if let Some(Value::String(s)) = doc.pointer_mut(path) {
        s.push_str(suffix);
    }
}

fn patch_remove(doc: &mut Value, path: &str) {
    let Some((parent, key)) = split_pointer(path) else { return };
    let Some(target) = doc.pointer_mut(&parent) else { return };
    match target {
        Value::Object(map) => {
            map.remove(&key);
        }
        Value::Array(arr) => {
            if let Ok(idx) = key.parse::<usize>()
                && idx < arr.len()
            {
                arr.remove(idx);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use mork_types::config::{Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH};
    use serde_json::json;

    use super::*;

    fn state(sid: &str) -> StreamState {
        let mut st = StreamState::for_folder("/work/factory", "/home/seat");
        st.set_vibe_expected(sid, MISTRAL_5_FLASH, Effort::Max);
        st
    }

    fn feed(st: &mut StreamState, v: Value, end: u64) {
        read_line(st, &v.to_string(), end);
    }

    #[test]
    fn parses_transcript_patches_steps_usage_steers_compaction_and_reply() {
        let sid = "11111111-1111-4111-8111-111111111111";
        let sid2 = "22222222-2222-4222-8222-222222222222";
        let mut st = state(sid);
        feed(&mut st, json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}}), 10);
        feed(
            &mut st,
            json!({"id": 2, "result": {"state": {"session": {
                "id": sid, "model": MISTRAL_5_0_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}
            }}}}),
            20,
        );
        assert!(st.session_started);
        assert_eq!(st.thread.as_deref(), Some(sid));
        assert_eq!(st.model.as_deref(), Some(MISTRAL_5_0_FLASH));

        feed(
            &mut st,
            json!({"method": "turn/steered", "params": {"sessionId": sid, "deliveryId": "u1", "messageEntryId": "m1"}}),
            30,
        );
        assert_eq!(st.staged, ["u1"]);
        feed(
            &mut st,
            json!({"method": "history/entryAdded", "params": {"sessionId": sid, "entry": {
                "id": "e1", "type": "effect", "title": "Run shell", "generationStatus": "in_progress",
                "detail": {"kind": "shell", "toolName": "bash", "input": {"command": "echo ok"}},
                "state": {"status": "running"}
            }}}),
            40,
        );
        assert_eq!(st.taken, ["u1"]);
        assert_eq!(st.steps.len(), 1);
        feed(
            &mut st,
            json!({"method": "history/entryUpdated", "params": {"sessionId": sid, "entryId": "e1", "patch": [
                {"op": "replace", "path": "/state/status", "value": "completed"},
                {"op": "replace", "path": "/generationStatus", "value": "completed"}
            ]}}),
            50,
        );
        assert!(!st.steps[0].failed);
        feed(
            &mut st,
            json!({"method": "history/entryAdded", "params": {"sessionId": sid, "entry": {
                "id": "a1", "type": "message", "role": "assistant", "generationStatus": "in_progress",
                "content": [{"type": "text", "text": "{\"outcome\":"}]
            }}}),
            60,
        );
        feed(
            &mut st,
            json!({"method": "history/entryUpdated", "params": {"sessionId": sid, "entryId": "a1", "patch": [
                {"op": "append", "path": "/content/0/text", "value": "\"working\"}"},
                {"op": "replace", "path": "/generationStatus", "value": "completed"}
            ]}}),
            70,
        );
        feed(
            &mut st,
            json!({"method": "session/statsUpdated", "params": {
                "sessionId": sid, "contextWindow": 1_048_576,
                "stats": {"sessionPromptTokens": 1000, "sessionCachedTokens": 300, "sessionCompletionTokens": 200, "contextTokens": 900}
            }}),
            80,
        );
        assert_eq!(st.token_totals[sid], Tokens { input: 700, cache_read: 300, cache_write: 0, output: 200 });
        assert_eq!(st.context.as_ref().map(|c| (c.used, c.window)), Some((900, Some(1_048_576))));

        feed(&mut st, json!({"method": "session/compacted", "params": {"oldSessionId": sid, "sessionId": sid2}}), 90);
        assert!(st.compacted);
        assert_eq!(st.thread.as_deref(), Some(sid2));

        feed(
            &mut st,
            json!({"method": "turn/completed", "params": {"sessionId": sid2, "turn": {"id": "t1", "status": "completed"}}}),
            100,
        );
        assert_eq!(st.result, Some(Ok(json!({"outcome": "working"}))));
    }

    #[test]
    fn maps_refusal_usage_limit_auth_expiry_and_failed_verification() {
        let sid = "33333333-3333-4333-8333-333333333333";
        let mut bad = state(sid);
        feed(&mut bad, json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}}), 10);
        feed(
            &mut bad,
            json!({"id": 2, "result": {"state": {"session": {"id": sid, "model": MISTRAL_5_FLASH, "reasoningEffort": "high"}}}}),
            20,
        );
        assert!(!bad.session_started);
        assert!(bad.thread.is_none());
        assert!(matches!(bad.result, Some(Err(ref e)) if e.contains("reasoningEffort mismatch")));

        for (code, check) in [
            ("refusal", (true, false, false)),
            ("usage_limit", (false, true, false)),
            ("sign_in_expired", (false, false, true)),
        ] {
            let mut st = state(sid);
            feed(&mut st, json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}}), 10);
            feed(
                &mut st,
                json!({"id": 2, "result": {"state": {"session": {"id": sid, "model": MISTRAL_5_FLASH, "reasoningEffort": "max"}}}}),
                20,
            );
            feed(
                &mut st,
                json!({"method": "turn/completed", "params": {"sessionId": sid, "turn": {
                    "id": "t1", "status": "failed", "error": {"code": code, "message": code}
                }}}),
                30,
            );
            assert_eq!((st.policy_refused, st.limit_rejected.is_some(), st.auth_expired), check, "{code}");
        }
    }
}
