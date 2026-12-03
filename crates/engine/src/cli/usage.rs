use mork_types::cost::Tokens;
use serde_json::Value;

use super::StreamState;

const CLAUDE_COUNTS: [&str; 4] = ["inputTokens", "cacheReadInputTokens", "cacheCreationInputTokens", "outputTokens"];
const APP_SERVER_COUNTS: [&str; 4] = ["inputTokens", "cachedInputTokens", "cacheWriteInputTokens", "outputTokens"];

pub(super) fn claude(st: &mut StreamState, ev: &Value) {
    let Some(session) = ev.get("session_id").and_then(Value::as_str) else { return };
    let Some(models) = ev.get("modelUsage").and_then(Value::as_object).filter(|m| !m.is_empty()) else { return };
    let total = models.values().try_fold(Tokens::default(), |total, model| {
        counts(model, CLAUDE_COUNTS).map(|tokens| total.saturating_add(tokens))
    });
    if let Some(total) = total {
        st.token_totals.insert(session.to_owned(), total);
    }
}

pub(super) fn codex_exec(st: &mut StreamState, ev: &Value) {
    let Some(thread) = st.thread.clone() else { return };
    let Some(tokens) = ev.get("usage").and_then(codex_record) else { return };
    st.token_totals.insert(thread, tokens);
}

// Codex counts the cached part in its input total.
pub(super) fn codex_record(usage: &Value) -> Option<Tokens> {
    counts(usage, ["input_tokens", "cached_input_tokens", "cache_write_input_tokens", "output_tokens"]).map(disjoint)
}

pub(super) fn codex_app_server(st: &mut StreamState, params: &Value) {
    let Some(thread) = params.get("threadId").and_then(Value::as_str) else { return };
    if st.thread.as_deref() == Some(thread) {
        codex_context(st, params);
    }
    let Some(tokens) = params.pointer("/tokenUsage/total").and_then(|u| counts(u, APP_SERVER_COUNTS)) else { return };
    st.token_totals.insert(thread.to_owned(), disjoint(tokens));
}

// The root thread's latest call is what its window holds now; a child thread's never is (fac-874).
fn codex_context(st: &mut StreamState, params: &Value) {
    let Some(used) = params.pointer("/tokenUsage/last/totalTokens").and_then(Value::as_u64) else { return };
    let window = params.pointer("/tokenUsage/modelContextWindow").and_then(Value::as_u64);
    if let (Some(model), Some(w)) = (&st.model, window) {
        st.windows.insert(model.clone(), w);
    }
    let window = window.or_else(|| st.model.as_ref().and_then(|model| st.windows.get(model).copied()));
    st.context = Some(super::ContextReport { used, window, model: st.model.clone() });
}

fn counts(v: &Value, fields: [&str; 4]) -> Option<Tokens> {
    Some(Tokens {
        input: v.get(fields[0])?.as_u64()?,
        cache_read: v.get(fields[1]).map_or(Some(0), Value::as_u64)?,
        cache_write: v.get(fields[2]).map_or(Some(0), Value::as_u64)?,
        output: v.get(fields[3])?.as_u64()?,
    })
}

fn disjoint(tokens: Tokens) -> Tokens {
    Tokens { input: tokens.input.saturating_sub(tokens.cache_read).saturating_sub(tokens.cache_write), ..tokens }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{StreamState, appserver, window_of};

    fn counts(total: u64) -> serde_json::Value {
        json!({"totalTokens": total, "inputTokens": total - 10, "cachedInputTokens": 0,
            "cacheWriteInputTokens": 0, "outputTokens": 10, "reasoningOutputTokens": 0})
    }

    // The thread's running total is ten times its last call, so reading the total shows.
    fn usage(thread: &str, last: u64, window: Option<u64>) -> String {
        let usage = json!({"total": counts(last * 10), "last": counts(last), "modelContextWindow": window});
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": thread, "turnId": "u", "tokenUsage": usage}})
            .to_string()
    }

    #[test]
    fn the_root_threads_last_call_and_window_are_the_context_and_a_childs_never() {
        let mut st = StreamState::default();
        appserver::read_line(
            &mut st,
            &json!({"id": 2, "result": {"thread": {"id": "t1"}, "model": "m"}}).to_string(),
            0,
        );
        appserver::read_line(&mut st, &usage("t1", 150_000, Some(272_000)), 0);
        appserver::read_line(&mut st, &usage("c1", 9_000, Some(1_000)), 0);
        let context = st.context.as_ref().map(|c| (c.used, c.window, c.model.as_deref()));
        assert_eq!(context, Some((150_000, Some(272_000), Some("m"))));
        assert_eq!(window_of(&st), Some(("m".to_owned(), 272_000)));
        assert_eq!(st.token_totals.keys().collect::<Vec<_>>(), ["c1", "t1"]);
        assert_eq!(st.token_totals["t1"].input, 1_499_990, "cost still reads the running total");
        appserver::read_line(&mut st, &usage("t1", 160_000, None), 0);
        assert_eq!(st.context.as_ref().map(|c| (c.used, c.window)), Some((160_000, Some(272_000))));
        assert_eq!(window_of(&st), Some(("m".to_owned(), 272_000)), "a report without a window keeps the known one");
    }
}
