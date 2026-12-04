// Each CLI's planner feeds the turn's step list: every update replaces the whole list.

use mork_types::config::Cli;
use mork_types::seen::{ListStep, StepStatus};
use serde_json::{Value, json};

use super::{StreamState, read_line};

const MAIN: &str = "72367b80-ba4b-4d62-8f41-da4e3d61f9d4";

fn shown(st: &StreamState) -> Vec<(&str, &str, StepStatus)> {
    st.list.iter().map(|s: &ListStep| (s.id.as_str(), s.words.as_str(), s.status)).collect()
}

fn app_server(st: &mut StreamState, line: Value) {
    read_line(Cli::Codex, true, st, &line.to_string(), 0);
}

#[test]
fn app_server_plan_replaces_the_list_and_ignores_a_child_thread() {
    use StepStatus::{Completed, InProgress, Pending};
    let mut st = StreamState::default();
    app_server(&mut st, json!({"id": 2, "result": {"thread": {"id": "root"}}}));
    let plan = |thread: &str, steps: Value| json!({"method": "turn/plan/updated", "params": {"threadId": thread, "turnId": "t1", "plan": steps}});
    app_server(
        &mut st,
        plan(
            "root",
            json!([
                {"step": "Read the parser", "status": "completed"},
                {"step": "  ", "status": "pending"},
                {"step": "Write the change", "status": "inProgress"},
                {"step": "Run the tests", "status": "later"},
            ]),
        ),
    );
    assert_eq!(
        shown(&st),
        [("1", "Read the parser", Completed), ("2", "Write the change", InProgress), ("3", "Run the tests", Pending)]
    );

    app_server(&mut st, plan("child", json!([{"step": "A child's step", "status": "pending"}])));
    assert_eq!(shown(&st).len(), 3);

    app_server(&mut st, plan("root", json!([{"step": "Run the tests", "status": "completed"}])));
    assert_eq!(shown(&st), [("1", "Run the tests", Completed)]);
}

#[test]
fn exec_todo_list_replaces_the_list_on_each_event() {
    use StepStatus::{Completed, Pending};
    let mut st = StreamState::default();
    let todo = |kind: &str, items: Value| {
        json!({"type": kind, "item": {"id": "item_3", "type": "todo_list", "items": items}}).to_string()
    };
    let first =
        todo("item.started", json!([{"text": "Read", "completed": false}, {"text": "Write", "completed": false}]));
    read_line(Cli::Codex, false, &mut st, &first, 0);
    assert_eq!(shown(&st), [("1", "Read", Pending), ("2", "Write", Pending)]);

    let updated =
        todo("item.updated", json!([{"text": "Read", "completed": true}, {"text": "Write", "completed": false}]));
    read_line(Cli::Codex, false, &mut st, &updated, 0);
    assert_eq!(shown(&st), [("1", "Read", Completed), ("2", "Write", Pending)]);

    let done =
        todo("item.completed", json!([{"text": "Read", "completed": true}, {"text": "Write", "completed": true}]));
    read_line(Cli::Codex, false, &mut st, &done, 0);
    assert_eq!(shown(&st), [("1", "Read", Completed), ("2", "Write", Completed)]);
    assert!(st.steps.is_empty());
}

// A step_update as agy's stream gives an update_steps call: its ACTIVE line, then its DONE line with an output.
fn update_steps(conversation: &str, state: &str, steps: Value, error: Option<&str>) -> String {
    let mut info = json!({"name": "update_steps", "parameters": {"steps": steps}});
    if state == "DONE" {
        info["output"] = json!("Created At: 2026-12-03T21:33:37+02:00\nCompleted At: 2026-12-03T21:33:55+02:00\nOK");
    }
    if let Some(e) = error {
        info["error"] = json!(e);
    }
    let update = json!({
        "conversation_id": conversation, "step_index": 65, "state": state, "step_type": "tool",
        "tool_name": "update_steps", "tool_info": info,
    });
    json!({"event": "step_update", "step_update": update}).to_string()
}

fn agy(st: &mut StreamState, line: &str) {
    read_line(Cli::Agy, false, st, line, 0);
}

#[test]
fn agy_retained_updates() {
    use StepStatus::{Completed, InProgress, Pending};
    let mut st = StreamState::default();
    let expected = [
        [Completed, Completed, Completed, InProgress, Pending],
        [Completed, Completed, Completed, Completed, Completed],
        [Completed, Completed, InProgress, Pending, Pending],
    ];
    let titles = [
        "Inspect lookback inputs and git range",
        "Run parallel Pulse research passes",
        "Verify findings and trace origins",
        "Deduplicate and file proposals",
        "Deliver Pulse report",
    ];
    for (i, line) in include_str!("agy-update-steps.jsonl").lines().enumerate() {
        let before = st.list.clone();
        agy(&mut st, line);
        if i % 2 == 0 {
            assert_eq!(st.list, before);
            continue;
        }
        let list = shown(&st);
        assert_eq!(list.len(), 5);
        for (n, item) in list.iter().enumerate() {
            assert_eq!(item.1, titles[n]);
            assert_eq!(item.2, expected[i / 2][n]);
        }
    }
}

#[test]
fn agy_update_steps_replaces_the_list_from_the_main_conversation_alone() {
    use StepStatus::{Completed, Failed, InProgress, Pending, Skipped};
    let mut st = StreamState::default();
    agy(&mut st, &json!({"event": "init", "init": {"conversation_id": MAIN, "model": "m"}}).to_string());
    let titles =
        ["Inspect lookback inputs", "Run research passes", "Verify findings", "File proposals", "Deliver report"];
    let steps = |statuses: [&str; 5]| -> Value {
        titles.iter().zip(statuses).map(|(title, status)| json!({"title": title, "status": status})).collect()
    };

    let early = steps(["done", "done", "in_progress", "pending", "pending"]);
    for state in ["ACTIVE", "DONE"] {
        agy(&mut st, &update_steps(MAIN, state, early.clone(), None));
    }
    let listed: Vec<_> = shown(&st).iter().map(|s| s.2).collect();
    assert_eq!(listed, [Completed, Completed, InProgress, Pending, Pending]);
    assert_eq!(shown(&st)[2], ("3", "Verify findings", InProgress));

    let mut fallback: Value = serde_json::from_str(&update_steps(MAIN, "DONE", steps(["done"; 5]), None)).unwrap();
    fallback["step_update"]["tool_name"] = json!(" ");
    agy(&mut st, &fallback.to_string());
    assert_eq!(shown(&st)[2], ("3", "Verify findings", Completed));
    agy(&mut st, &update_steps(MAIN, "DONE", early, None));

    // A subagent's own call and a call that failed leave the list as it was.
    let other = steps(["done"; 5]);
    agy(&mut st, &update_steps("subagent-conversation", "DONE", other.clone(), None));
    agy(&mut st, &update_steps(MAIN, "ACTIVE", other.clone(), None));
    agy(&mut st, &update_steps(MAIN, "DONE", other, Some("invalid steps")));
    let listed: Vec<_> = shown(&st).iter().map(|s| s.2).collect();
    assert_eq!(listed, [Completed, Completed, InProgress, Pending, Pending]);

    let later = steps(["done", "skipped", "failed", "done", "pending"]);
    agy(&mut st, &update_steps(MAIN, "DONE", later, None));
    let listed: Vec<_> = shown(&st).iter().map(|s| s.2).collect();
    assert_eq!(listed, [Completed, Skipped, Failed, Completed, Pending]);
}

#[test]
fn the_new_statuses_keep_their_wire_names() {
    assert_eq!(serde_json::to_string(&StepStatus::Skipped).ok().as_deref(), Some("\"skipped\""));
    assert_eq!(serde_json::to_string(&StepStatus::Failed).ok().as_deref(), Some("\"failed\""));
}
