//! The CLIs (1.4.8): how `claude`, `codex` and `agy` are called, and one parser per stream format
//! (1.12.3).

pub mod agy;
pub mod appserver;
pub mod claude;
pub mod claude_hooks;
pub mod codex;
mod command;
pub mod history;
pub mod limits;
pub mod live;
pub mod turn;
mod usage;
pub mod vibe;
pub mod vibe_stream;

use serde_json::Value;

/// What a stream showed, reconstructed by reading its recorded lines in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamState {
    /// The Claude account captured before this job started, retained across engine restarts.
    pub account: Option<mork_types::usage::Account>,
    /// Claude's `system/init`, Codex's `thread.started` or agy's `init` was seen.
    pub session_started: bool,
    /// Codex's thread id, or agy's conversation id.
    pub thread: Option<String>,
    /// The complete result, once seen: the reply, or the turn's error. A reply the CLI gave
    /// that isn't JSON is its words, a string.
    pub result: Option<Result<Value, String>>,
    /// Claude's session cost so far (`total_cost_usd`), when reported.
    pub cost_usd: Option<f64>,
    /// Running usage by session or Codex thread, including child threads (fac-526).
    pub token_totals: std::collections::BTreeMap<String, mork_types::cost::Tokens>,
    /// A `rate_limit_event` with status `rejected` was seen: its reset, in epoch seconds, when
    /// known.
    pub limit_rejected: Option<Option<i64>>,
    pub rejected_pool: Option<String>,
    /// A model credit rejection, with its reset in epoch seconds when reported.
    pub credit_rejected: Option<Option<i64>>,
    /// Claude refused the turn's login (`authentication_failed`): its pool needs a new one.
    pub auth_expired: bool,
    /// The provider refused the turn for a content policy (fac-827).
    pub policy_refused: bool,
    /// agy's first terminal `result` matched the exact requested-entity 404 error.
    pub entity_not_found: bool,
    /// The steps, in words, once each (1.4.8, Claude 8; Codex 4).
    pub steps: Vec<Step>,
    /// What the seat says it is doing until its next step (Codex's commentary).
    pub doing: Option<String>,
    /// What the context window holds now (Claude 9, fac-681; Codex's app-server, fac-874); unknown for `codex exec`.
    pub context: Option<ContextReport>,
    /// The model agy's `init` event or Codex's thread answer reported, attached to its context reports (fac-681).
    pub model: Option<String>,
    /// The usage-limit windows the stream reported, latest first per window.
    pub limits: Vec<limits::Window>,
    /// The working folder and HOME of the job, for shortening paths.
    pub folder: String,
    pub home: String,
    /// Claude's latest main-thread call: its message id, its count and its prompt part.
    pub last_call: Option<(String, u64, u64)>,
    /// Each model's context window, from a Claude result's `modelUsage` or Codex's token usage.
    pub windows: std::collections::BTreeMap<String, u64>,
    /// Text and thinking waiting for the next step of their thread: the turn's own (none), or a
    /// subagent's, by the tool call that ran it (fac-96).
    pub pending: std::collections::BTreeMap<Option<String>, Vec<mork_types::seen::Detail>>,
    /// Each detail's identity in the stream, so a line read twice adds none.
    pub detail_keys: std::collections::BTreeSet<String>,
    /// Details were left out, to keep within `turn::DETAILS_MAX`.
    pub details_cut: bool,
    /// The agent's own step list, its steps in the order they were made (fac-128).
    pub list: Vec<mork_types::seen::ListStep>,
    /// The planner's calls waiting for their results, by tool call: its name and its input.
    pub planner_calls: std::collections::BTreeMap<String, (String, Value)>,
    /// When the engine read the line in hand, in epoch ms; none when no read of it was stamped
    /// (fac-206).
    pub at: Option<i64>,
    /// When the turn started (Claude's `system/init`, Codex's `thread.started`) and ended (its
    /// result), as read.
    pub started_ms: Option<i64>,
    pub ended_ms: Option<i64>,
    /// Messages delivered into the turn, by id, awaiting evidence that the model read them (fac-389).
    pub staged: Vec<String>,
    /// The delivered messages the model read before its reply (fac-389).
    pub taken: Vec<String>,
    /// Delivered messages' first positions among the turn's own steps; only taken ones are published (fac-406).
    pub read_at: std::collections::BTreeMap<String, usize>,
    /// Codex's latest agent message, its reply once its turn completed (app-server).
    pub last_text: Option<String>,
    // A later completion of a model item already seen cannot acknowledge newer input.
    codex_output: std::collections::BTreeSet<String>,
    // The active retry stays visible even as older notices move through the turn stream.
    retry: Option<String>,
    /// The model answered the turn's prompt: an output of its own on the main thread (fac-620).
    pub answered: bool,
    /// The session's context was compacted during the turn (fac-620).
    pub compacted: bool,
    /// The known secrets a shell step's label and command are masked with; none by default.
    pub masks: std::sync::Arc<crate::secrets::Secrets>,
    pub(super) vibe: vibe_stream::VibeState,
}

/// One step, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub tool: String,
    pub failed: bool,
    pub id: String,
    pub words: String,
    pub command: Option<mork_types::seen::CommandView>,
    /// The text and thinking its thread gave since its step before (fac-96).
    pub details: Vec<mork_types::seen::Detail>,
    /// The subagent's tool call it ran under; none for the turn's own.
    pub thread: Option<String>,
    /// When it started and ended, as read (fac-206).
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextReport {
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
}

impl StreamState {
    /// Counts each invocation once even when the stream repeats its completion.
    pub fn tool_counts(&self) -> mork_types::cost::ToolCounts {
        let mut counts = mork_types::cost::ToolCounts::default();
        for step in &self.steps {
            counts.calls += 1;
            if step.failed {
                counts.failed += 1;
                *counts.by.entry(step.tool.clone()).or_default() += 1;
            }
        }
        counts
    }

    /// A stream of a seat working in `folder` with HOME set to `home`.
    pub fn for_folder(folder: &str, home: &str) -> Self {
        Self { folder: folder.to_owned(), home: home.to_owned(), ..Self::default() }
    }

    /// Sets the expected session identity, model, and effort verified on Vibe `session/start` and `session/resume`.
    pub fn set_vibe_expected(&mut self, session: &str, model: &str, effort: mork_types::config::Effort) {
        self.vibe.expected = Some(vibe::Expected { session: session.to_owned(), model: model.to_owned(), effort });
    }
}

/// Whether a job's stream is Codex's app-server's: a live Codex turn's (fac-389).
pub fn app_server(spec: &mork_types::job::JobSpec) -> bool {
    matches!(spec.live, Some(mork_types::job::Live::Codex { .. }))
}

/// Reads a complete turn stream line at its absolute ending byte position, in the command's format.
pub fn read_line(cli: mork_types::config::Cli, app_server: bool, st: &mut StreamState, line: &str, end: u64) {
    match cli {
        mork_types::config::Cli::Claude => claude::read_line(st, line),
        mork_types::config::Cli::Codex if app_server => appserver::read_line(st, line, end),
        mork_types::config::Cli::Codex => codex::read_line(st, line),
        mork_types::config::Cli::Agy => agy::read_line(st, line),
        mork_types::config::Cli::Vibe => vibe_stream::read_line(st, line, end),
    }
}

/// Dollars as millionths of a dollar, as the state keeps a cost (1.4.8, Claude 7).
pub fn micros(usd: f64) -> u64 {
    // why: a cost is never negative, and far below u64's range in millionths.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let m = (usd.max(0.0) * 1_000_000.0).round() as u64;
    m
}

/// The context window the stream showed, with its model: the latest call's model, else the
/// one model the result named (Claude 9).
pub fn window_of(st: &StreamState) -> Option<(String, u64)> {
    let model = st.context.as_ref().and_then(|c| c.model.clone());
    match model {
        Some(m) => st.windows.get(&m).map(|w| (m, *w)),
        None => st.windows.iter().next().map(|(m, w)| (m.clone(), *w)),
    }
}

#[cfg(test)]
mod planner_tests;

#[cfg(test)]
mod tool_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_outcomes_once_across_cli_streams() {
        for (read, name, events) in [
            (
                claude::read_line as fn(&mut StreamState, &str),
                "Bash",
                vec![
                    json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash"},{"type":"tool_use","id":"b","name":"Bash"}]}}),
                    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true},{"type":"tool_result","tool_use_id":"b"}]}}),
                ],
            ),
            (
                codex::read_line,
                "command_execution",
                vec![
                    json!({"type":"item.completed","item":{"type":"command_execution","id":"a","exit_code":1}}),
                    json!({"type":"item.completed","item":{"type":"command_execution","id":"b","exit_code":0}}),
                ],
            ),
            (
                |st, line| appserver::read_line(st, line, 0),
                "example",
                vec![
                    json!({"method":"item/completed","params":{"item":{"type":"dynamicToolCall","tool":"example","id":"a","success":false}}}),
                    json!({"method":"item/completed","params":{"item":{"type":"dynamicToolCall","tool":"example","id":"b","success":true}}}),
                ],
            ),
            (
                agy::read_line,
                "read_file",
                vec![
                    json!({"event":"step_update","step_update":{"step_type":"tool","step_index":1,"tool_name":"read_file","state":"DONE","tool_info":{"error":"missing"}}}),
                    json!({"event":"step_update","step_update":{"step_type":"tool","step_index":2,"tool_name":"read_file","state":"DONE"}}),
                ],
            ),
        ] {
            let mut stream = StreamState::default();
            for event in events.iter().chain(&events) {
                read(&mut stream, &event.to_string());
            }
            assert_eq!(
                serde_json::to_value(stream.tool_counts()).unwrap(),
                json!({"calls":2,"failed":1,"by":{name:1}})
            );
        }
    }
}
