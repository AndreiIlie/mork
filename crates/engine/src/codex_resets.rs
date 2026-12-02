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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_700_000_000_000;

    fn answer(reset: Value) -> String {
        json!({"data": {"scheduled_reset": reset, "active_watch": {"status": "watching"}, "latest_reset": null}})
            .to_string()
    }

    fn scheduled(reset_type: &str, text: &str) -> Value {
        json!({
            "id": "r1", "status": "scheduled", "reset_type": reset_type, "announced_at": "2027-01-15T07:00:00Z",
            "scheduled_for": "2027-01-15T08:00:00.250+02:00", "text": text,
            "source": {"type": "x_post", "author": "someone", "url": "https://x.com/someone/status/1"}
        })
    }

    #[test]
    fn a_scheduled_reset_ahead_becomes_the_feed_entry() {
        let at = mork_core::state::names::rfc3339_ms("2027-01-15T06:00:00.250Z").unwrap();
        let regular = parse_response(200, &answer(scheduled("regular", " Limits  reset\ntonight ")), NOW).unwrap();
        let url = Some("https://x.com/someone/status/1".to_owned());
        assert_eq!(regular, Some(ResetEntry { at_ms: at, note: Some("Limits reset tonight".into()), url }));
        let banked = parse_response(200, &answer(scheduled("banked", "Reset\u{1b} soon")), NOW).unwrap().unwrap();
        assert_eq!(banked.note.as_deref(), Some("banked: Reset soon"));
        let said = parse_response(200, &answer(scheduled("banked", "A Banked reset")), NOW).unwrap().unwrap();
        assert_eq!(said.note.as_deref(), Some("A Banked reset"));
        for (kind, fallback) in [("banked", "banked reset"), ("regular", "regular reset")] {
            let entry = parse_response(200, &answer(scheduled(kind, " \n")), NOW).unwrap().unwrap();
            assert_eq!(entry.note.as_deref(), Some(fallback));
        }
        let long = parse_response(200, &answer(scheduled("regular", &"word ".repeat(60))), NOW).unwrap().unwrap();
        let note = long.note.unwrap();
        assert_eq!((note.chars().count(), note.ends_with("word…")), (160, true));
    }

    #[test]
    fn only_a_web_source_url_is_kept() {
        for (url, kept) in [
            (json!("http://example.com/a"), true),
            (json!("javascript:alert(1)"), false),
            (json!("https://example.com/a b"), false),
            (json!("https://"), false),
            (json!("https://?q=1"), false),
            (json!("https:///status"), false),
            (json!("https://:8080/status"), false),
            (json!("https://example.com:8443/a?b#c"), true),
            (json!("https://büro.example/post"), true),
            (json!(7), false),
        ] {
            let mut reset = scheduled("regular", "x");
            reset["source"] = json!({"type": "observed", "url": url});
            let entry = parse_response(200, &answer(reset), NOW).unwrap().unwrap();
            assert_eq!(entry.url.is_some(), kept, "{url}");
        }
        let mut observed = scheduled("regular", "x");
        observed["source"] = json!({"type": "observed"});
        assert_eq!(parse_response(200, &answer(observed), NOW).unwrap().unwrap().url, None);
    }

    #[test]
    fn nothing_scheduled_ahead_clears_the_feed_entry() {
        let with = |key: &str, value: Value| {
            let mut reset = scheduled("regular", "x");
            reset[key] = value;
            answer(reset)
        };
        let at = mork_core::state::names::rfc3339_ms("2027-01-15T06:00:00.250Z").unwrap();
        for body in [
            json!({"data": {"active_watch": {"status": "watching", "scheduled_for": "2027-01-15T08:00:00Z"}}})
                .to_string(),
            answer(Value::Null),
            with("status", json!("completed")),
            with("status", Value::Null),
            with("scheduled_for", Value::Null),
            with("scheduled_for", json!("2020-01-01T00:00:00Z")),
        ] {
            assert_eq!(parse_response(200, &body, NOW), Ok(None), "{body}");
        }
        assert_eq!(parse_response(200, &answer(scheduled("regular", "x")), at), Ok(None));
    }

    #[test]
    fn a_failed_or_malformed_answer_is_an_error() {
        let with = |value: Value| {
            let mut reset = scheduled("regular", "x");
            reset["scheduled_for"] = value;
            answer(reset)
        };
        for (status, body) in [
            (429, answer(Value::Null)),
            (503, String::new()),
            (200, "not json".to_owned()),
            (200, json!({"data": []}).to_string()),
            (200, json!({}).to_string()),
            (200, answer(json!("soon"))),
            (200, with(json!("2027-01-15 08:00:00Z"))),
            (200, with(json!("2027-01-15T08:00:00"))),
            (200, with(json!("tomorrow"))),
            (200, with(json!(1_800_000_000))),
        ] {
            assert!(parse_response(status, &body, NOW).is_err(), "{status} {body}");
        }
    }
}
