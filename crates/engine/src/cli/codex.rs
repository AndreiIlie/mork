//! How Codex is called, and what its app-server's stream (`appserver`) shares with Mork's own reads of it.

use mork_types::config::Seat;
use serde_json::Value;

use crate::config_edit::toml_string;

use super::{StreamState, turn};

/// A tool's item: one step, ended once it completed.
pub(super) fn tool_item(st: &mut StreamState, it: &Value, completed: bool) {
    let id = it.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty() {
        return;
    }
    let is_command = matches!(it["type"].as_str(), Some("command_execution" | "commandExecution"));
    let raw = it.get("command").and_then(Value::as_str).filter(|c| !c.trim().is_empty());
    let (words, command) = match raw {
        Some(c) => super::command::display(c, None, &st.masks),
        None => (step_words(it, &st.folder, &st.home, &st.masks), None),
    };
    let words: String = words.chars().take(100).collect();
    // An item seen only complete starts and ends at once (fac-206).
    match st.steps.iter_mut().find(|s| s.id == id) {
        // Its completion may say what its start didn't, as a search's query.
        Some(s) if completed && (raw.is_some() || !is_command) => {
            if let Some(tool) = it["tool"].as_str() {
                s.tool = tool.into();
            }
            s.words = words;
            s.command = command;
        }
        Some(_) => {}
        None => {
            // Commentary says what the seat is doing until the next step.
            st.doing = None;
            let tool = it["tool"].as_str().or_else(|| it["type"].as_str()).unwrap_or("tool");
            turn::step(st, None, id, tool, words, command);
        }
    }
    if completed {
        turn::ended(st, id, tool_failed(it));
    }
}

fn tool_failed(item: &Value) -> bool {
    let exit = item.get("exit_code").or_else(|| item.get("exitCode")).and_then(Value::as_i64);
    matches!(item["status"].as_str(), Some("failed" | "declined"))
        || exit.is_some_and(|code| code != 0)
        || !item["error"].is_null()
        || item["success"].as_bool() == Some(false)
        || item.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
}

/// What the seat says it is doing, until its next step.
pub(super) fn commentary(st: &mut StreamState, line: &str) {
    if !line.is_empty() {
        st.doing = Some(line.to_owned());
    }
}

// A tool item can arrive without a command. Its event fields then supply the step label.
pub(crate) fn step_words(it: &Value, folder: &str, home: &str, masks: &crate::secrets::Secrets) -> String {
    let field = |k: &str| it.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let kind = field("type").unwrap_or("");
    let words = match kind {
        "file_change" | "fileChange" => {
            let changes = it.get("changes").and_then(Value::as_array).into_iter().flatten();
            let paths: Vec<String> = changes
                .filter_map(|x| x.get("path").and_then(Value::as_str))
                .map(|p| super::claude::path_words(&masks.mask(p), folder, home))
                .collect();
            (!paths.is_empty()).then(|| format!("Changed {}", paths.join(", ")))
        }
        "web_search" | "webSearch" => field("query").map(|q| format!("Searched the web for {q}")),
        "mcp_tool_call" | "mcpToolCall" => {
            field("tool").map(|t| field("server").map_or_else(|| t.to_owned(), |s| format!("{s}.{t}")))
        }
        _ => field("tool").map(str::to_owned),
    };
    masks.mask(&words.unwrap_or_else(|| kind.to_owned()))
}

/// The words of an error event, or of its `error`.
pub(super) fn error_words(ev: &Value) -> String {
    ev.get("error")
        .and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str()))
        .or_else(|| ev.get("message").and_then(Value::as_str))
        .unwrap_or("codex failed")
        .to_owned()
}

/// Where a Codex that must not renew its login is told to, a container's and Mork's usage read: nothing answers there.
pub const RENEWS_AT: &str = "http://127.0.0.1:1/none";

// How Codex words a refused login once it can't renew it: with that address, through a proxy, or at its account check.
const LOGIN_REFUSED: [&str; 5] =
    [RENEWS_AT, "Failed to refresh token", "could not be refreshed", "unauthorized (401)", "(HTTP 401)"];

/// Whether a container's Codex ended its turn on a login that its provider refused.
pub fn login_refused(words: &str) -> bool {
    LOGIN_REFUSED.iter().any(|w| words.contains(w))
}

/// The app-server Mork runs for itself on the host, to read the usage or renew the login.
pub fn app_server() -> Vec<String> {
    vec!["codex".into(), "app-server".into()]
}

/// `codex app-server` for a turn (fac-389). Its thread, prompt and schema are spoken on its stdin, and the messages
/// delivered steer its turn.
pub fn app_server_argv(seat: &Seat, style: Option<&str>, context_cap: Option<u64>) -> Vec<String> {
    let mut a: Vec<String> = vec!["codex".into(), "-c".into(), format!("model={}", toml_string(&seat.model))];
    a.extend(["-c".into(), format!("model_reasoning_effort={}", seat.effort.as_str())]);
    a.extend(settings(context_cap));
    let search = if seat.web { "live" } else { "disabled" };
    a.extend(["-c".into(), format!("web_search=\"{search}\"")]);
    a.extend(style_settings(style));
    a.push("app-server".into());
    a
}

// Full access inside its container, nothing waiting on a person (fac-127), and unused built-in instructions and
// features turned off so turns keep a lean prompt without tool noise (fac-692).
fn settings(context_cap: Option<u64>) -> Vec<String> {
    let mut args: Vec<String> = [
        "sandbox_mode=danger-full-access",
        "approval_policy=never",
        "allow_login_shell=false",
        "features.apps=false",
        "features.default_mode_request_user_input=false",
        "include_permissions_instructions=false",
        "include_apps_instructions=false",
        "include_collaboration_mode_instructions=false",
        "features.plugins=false",
        "agents.enabled=false",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
    ]
    .into_iter()
    .flat_map(|c| ["-c".to_owned(), c.to_owned()])
    .collect();
    if let Some(cap) = context_cap {
        // Codex clamps the compaction threshold to 90% of the raw window.
        let raw_window = (cap * 10).div_ceil(9);
        args.extend([
            "-c".into(),
            format!("model_context_window={raw_window}"),
            "-c".into(),
            format!("model_auto_compact_token_limit={cap}"),
            "-c".into(),
            "model_auto_compact_token_limit_scope=\"total\"".into(),
        ]);
    }
    args
}

// A planner's or foreman's output style as its developer instructions (fac-596).
fn style_settings(style: Option<&str>) -> Vec<String> {
    style
        .map(|text| ["-c".into(), format!("developer_instructions={}", toml_string(text))])
        .into_iter()
        .flatten()
        .collect()
}
