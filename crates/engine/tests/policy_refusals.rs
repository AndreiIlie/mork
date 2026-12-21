// fac-827: each CLI's parser marks a provider's content policy refusal, and nothing else, as `policy_refused`.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mork_engine::cli::{StreamState, agy, appserver, claude, codex, vibe_stream};
use serde_json::{Value, json};

// The provider's wording in the fac-848 incident, and Codex's own when the provider sends no message.
const CYBER: &str =
    "This content was flagged for possible cybersecurity risk. If this seems wrong, try rephrasing your request.";
const CODEX_CYBER: &str = "This request has been flagged for possible cybersecurity risk.";
const CODEX_BIO: &str = "This content was flagged for possible biological risk.";

fn read(read: fn(&mut StreamState, &str), events: &[Value]) -> StreamState {
    let mut st = StreamState::default();
    for e in events {
        read(&mut st, &e.to_string());
    }
    st
}

fn app_server(events: &[Value]) -> StreamState {
    let mut st = StreamState::default();
    let mut end = 0;
    for e in events {
        let line = e.to_string();
        end += line.len() as u64 + 1;
        appserver::read_line(&mut st, &line, end);
    }
    st
}

fn turn_error(code: &str, message: &str) -> Value {
    json!({"message": message, "codexErrorInfo": code, "additionalDetails": null})
}

fn error_notice(code: &str, message: &str) -> Value {
    json!({"method": "error", "params": {"threadId": "thr", "turnId": "t1", "willRetry": false,
        "error": turn_error(code, message)}})
}

fn failed_turn(code: &str, message: &str) -> Value {
    json!({"method": "turn/completed", "params": {"threadId": "thr",
        "turn": {"id": "t1", "items": [], "status": "failed", "error": turn_error(code, message)}}})
}

fn opened() -> Value {
    json!({"id": 2, "result": {"thread": {"id": "thr"}, "model": "gpt-6.2-sol"}})
}

#[test]
fn app_server_flags_the_refusal_codes_from_either_event_and_never_their_words_alone() {
    for code in ["cyberPolicy", "bioPolicy", "misalignmentPolicyViolation"] {
        let both = app_server(&[opened(), error_notice(code, CYBER), failed_turn(code, CYBER)]);
        assert!(both.policy_refused, "{code}");
        assert_eq!(both.result, Some(Err(CYBER.into())), "{code}");
        // A turn/completed alone still carries it.
        assert!(app_server(&[opened(), failed_turn(code, CYBER)]).policy_refused, "{code}");
    }
    // Codex's `other`, with the same words, is no refusal; nor are its codes that aren't the provider's.
    let other = format!("stream disconnected before completion: {CYBER}");
    for code in ["other", "policyCapacityUnavailable", "tooManyDenials", "inferenceHookDenied"] {
        let st = app_server(&[opened(), error_notice(code, &other), failed_turn(code, &other)]);
        assert!(!st.policy_refused && st.result.as_ref().is_some_and(Result::is_err), "{code}");
    }
}

#[test]
fn codex_exec_flags_the_cyber_and_bio_words_and_no_other_failure() {
    for words in [CYBER, CODEX_CYBER, CODEX_BIO] {
        let st = read(
            codex::read_line,
            &[
                json!({"type": "thread.started", "thread_id": "thr"}),
                json!({"type": "error", "message": words}),
                json!({"type": "turn.failed", "error": {"message": words}}),
            ],
        );
        assert!(st.policy_refused, "{words}");
        assert_eq!(st.result, Some(Err(words.into())));
    }
    let st = read(codex::read_line, &[json!({"type": "turn.failed", "error": {"message": "stream disconnected"}})]);
    assert!(!st.policy_refused && st.result.is_some());
}

fn claude_result(stop_reason: &str, text: &str) -> Value {
    json!({"type": "result", "subtype": "success", "is_error": true, "stop_reason": stop_reason,
        "terminal_reason": "api_error", "result": text, "session_id": "s", "total_cost_usd": 0.0})
}

#[test]
fn claude_flags_an_error_result_that_stopped_for_refusal() {
    let refusal = "API Error: Opus 4.8's safeguards flagged this message.";
    let st = read(claude::read_line, &[claude_result("refusal", refusal)]);
    assert!(st.policy_refused);
    assert_eq!(st.result, Some(Err(refusal.into())));

    let st = read(claude::read_line, &[claude_result("end_turn", "API Error: 500 Internal server error")]);
    assert!(!st.policy_refused && st.result.as_ref().is_some_and(Result::is_err));
    // A usable reply stays: a later refusal result neither replaces it nor flags the turn.
    let ok =
        json!({"type": "result", "subtype": "success", "is_error": false, "structured_output": {"outcome": "working"}});
    let st = read(claude::read_line, &[ok, claude_result("refusal", refusal)]);
    assert!(!st.policy_refused && st.result.as_ref().is_some_and(Result::is_ok));
}

fn agy_result(error: &str) -> Value {
    json!({"event": "result", "result": {"conversation_id": "c", "status": "ERROR", "response": "", "error": error,
        "finished_reason": "error"}})
}

#[test]
fn agy_flags_its_content_filter_words() {
    let st = read(agy::read_line, &[agy_result("The response was blocked by content safety filters.")]);
    assert!(st.policy_refused);
    assert!(st.result.as_ref().is_some_and(Result::is_err));
    let st = read(agy::read_line, &[agy_result("conversation \"c\" not found")]);
    assert!(!st.policy_refused && st.result.as_ref().is_some_and(Result::is_err));
}

#[test]
fn vibe_flags_refusal_code_and_no_other_failure() {
    let sid = "11111111-1111-4111-8111-111111111111";
    let run = |events: &[Value]| {
        let mut st = StreamState::default();
        st.set_vibe_expected(sid, mork_types::config::MISTRAL_5_FLASH, mork_types::config::Effort::Max);
        let mut end = 0;
        for e in events {
            let line = e.to_string();
            end += line.len() as u64 + 1;
            vibe_stream::read_line(&mut st, &line, end);
        }
        st
    };
    let open = [
        json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}}),
        json!({"id": 2, "result": {"state": {"session": {
            "id": sid, "model": mork_types::config::MISTRAL_5_FLASH, "reasoningEffort": "max", "status": {"type": "idle"}
        }}}}),
    ];
    let refused = run(&[
        open[0].clone(),
        open[1].clone(),
        json!({"method": "turn/completed", "params": {"sessionId": sid, "turn": {
            "id": "t1", "status": "failed", "error": {"code": "refusal", "message": "blocked"}
        }}}),
    ]);
    assert!(refused.policy_refused && refused.result == Some(Err("blocked".into())));
    let other = run(&[
        open[0].clone(),
        open[1].clone(),
        json!({"method": "turn/completed", "params": {"sessionId": sid, "turn": {
            "id": "t1", "status": "failed", "error": {"code": "backend_error", "message": "502"}
        }}}),
    ]);
    assert!(!other.policy_refused && other.result.as_ref().is_some_and(Result::is_err));
}
