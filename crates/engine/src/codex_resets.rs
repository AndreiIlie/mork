// The announced Codex resets feed (fac-843): one read of its status, and its answer parsed apart from the call.

use std::time::Duration;

use mork_types::usage::ResetEntry;
use serde_json::Value;

const BODY_LIMIT: u64 = 256 * 1024;
const NOTE_CHARS: usize = 160;

/// Reads the feed at `url` once: the reset it announces ahead, none when it schedules none, or why the read failed.
pub(crate) fn read(url: &str) -> Result<Option<ResetEntry>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(3)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let mut resp = agent.get(url).header("Accept", "application/json").call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body = if status == 200 {
        resp.body_mut().with_config().limit(BODY_LIMIT).read_to_string().map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    parse_response(status, &body, crate::clock::now_ms())
}

/// The feed's answer read at `now`: the reset its `data.scheduled_reset` schedules ahead, none when it schedules none,
/// or why the answer can't be used. Any status but 200 is an error.
pub(crate) fn parse_response(status: u16, body: &str, now: i64) -> Result<Option<ResetEntry>, String> {
    if status != 200 {
        return Err(format!("the feed answered HTTP {status}"));
    }
    let v: Value = serde_json::from_str(body).map_err(|e| format!("the feed's answer isn't JSON: {e}"))?;
    let data = v.get("data").filter(|d| d.is_object()).ok_or("the feed's answer has no `data` object")?;
    let reset = match data.get("scheduled_reset") {
        None | Some(Value::Null) => return Ok(None),
        Some(r @ Value::Object(_)) => r,
        Some(_) => return Err("the feed's `scheduled_reset` isn't an object".into()),
    };
    if reset.get("status").and_then(Value::as_str) != Some("scheduled") {
        return Ok(None);
    }
    let at_ms = match reset.get("scheduled_for") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(at)) => {
            mork_core::agents::resets::timestamp_ms(at).ok_or("the feed's `scheduled_for` isn't an RFC 3339 instant")?
        }
        Some(_) => return Err("the feed's `scheduled_for` isn't a string".into()),
    };
    if at_ms <= now {
        return Ok(None);
    }
    let url = reset.pointer("/source/url").and_then(Value::as_str).filter(|u| crate::config_checks::web_url(u));
    Ok(Some(ResetEntry { at_ms, note: Some(note(reset)), url: url.map(str::to_owned) }))
}

fn note(reset: &Value) -> String {
    let banked = reset.get("reset_type").and_then(Value::as_str) == Some("banked");
    let text = reset.get("text").and_then(Value::as_str).unwrap_or_default();
    let words: Vec<&str> =
        text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    let text = words.join(" ");
    let note = match (text.is_empty(), banked) {
        (true, true) => "banked reset".to_owned(),
        (true, false) => "regular reset".to_owned(),
        (false, true) if !text.to_lowercase().contains("banked") => format!("banked: {text}"),
        (false, _) => text,
    };
    if note.chars().count() <= NOTE_CHARS {
        return note;
    }
    let cut: String = note.chars().take(NOTE_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}
