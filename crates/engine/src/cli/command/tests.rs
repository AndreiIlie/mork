use std::sync::Arc;

use serde_json::json;

use super::display;
use crate::cli::{StreamState, agy, appserver, claude, codex, turn};
use crate::secrets::Secrets;

#[test]
fn labels_describe_the_invocation_and_keep_its_original_spelling() {
    for (raw, label) in [
        ("cat crates/core/lib.rs", "Read lib.rs"),
        (r#"/bin/bash -c "sed -n '58,125p' crates/core/act_found.rs""#, "Read act_found.rs (58-125)"),
        ("rg -n 'held_words' crates/core", "Search held_words in crates/core"),
        ("rg -r 'new text' 'old text' src", "Search old text in src"),
        ("rg -nr new old", "Search old"),
        ("rg -rnew old", "Search old"),
        ("grep -rin 'two words' 'my files'", "Search two words in my files"),
        ("mork ctl card.show fac-751", "Read card notes"),
        ("git status --short", "Check working tree status"),
        ("git diff -- crates", "Show file changes"),
        ("/bin/bash -lc 'git diff --stat'", "Summarize file changes"),
        ("mork ctl memory.search 'door timing'", "Search memory for door timing"),
        ("mork ctl memory.read factory wall-tests", "Read wall-tests from factory memory"),
        ("/bin/bash -c 'pwd'", "pwd"),
        ("/bin/sh -c 'git status && pwd'", "git status && pwd"),
        ("/bin/bash -c 'echo one\necho two'", "echo one"),
        ("rg --files", "rg --files"),
    ] {
        let (words, command) = display(raw, None, &Secrets::default());
        assert_eq!(words, label);
        let command = command.unwrap();
        assert_eq!(command.text, raw);
        assert!(!command.cut);
    }
}

#[test]
fn every_stream_publishes_command_details() {
    let raw = "git diff --stat";
    let shell_label = "Summarize file changes";
    let description = "A description supplied by Claude";
    let item = json!({"id": "1", "type": "commandExecution", "command": raw});
    let tool =
        json!({"type": "tool_use", "id": "1", "name": "Bash", "input": {"command": raw, "description": description}});
    let cli_events = [
        (
            (|st, line| appserver::read_line(st, line, 0)) as fn(&mut StreamState, &str),
            json!({"method":"item/started","params":{"item":item}}),
            shell_label,
            false,
        ),
        (
            (|st, line| appserver::read_line(st, line, 0)) as fn(&mut StreamState, &str),
            json!({"method":"item/completed","params":{"item":{"id":"1","type":"commandExecution","command":raw,"exitCode":1}}}),
            shell_label,
            true,
        ),
        (
            codex::read_line,
            json!({"type":"item.completed","item":{"type":"command_execution","id":"1","command":raw}}),
            shell_label,
            false,
        ),
        (
            agy::read_line,
            json!({"event":"step_update","step_update":{"step_type":"tool","step_index":1,"tool_info":{"parameters":{"CommandLine":raw}}}}),
            shell_label,
            false,
        ),
        (claude::read_line, json!({"type":"assistant","message":{"content":[tool]}}), description, false),
    ];
    for (read, event, label, failed) in cli_events {
        let mut st = StreamState::default();
        read(&mut st, &event.to_string());
        let view = turn::turn_of(&st, &Default::default());
        assert_eq!(view.steps.len(), 1);
        assert_eq!(view.steps[0].words, label);
        assert_eq!(view.steps[0].command.as_ref().map(|c| c.text.as_str()), Some(raw));
        assert_eq!(json!(view)["steps"][0]["failed"], failed);
    }
}

const SECRET: &str = "SENTINEL-chat-command-secret-41";

#[test]
fn labels_mask_secrets_reassembled_by_shell_parsing() {
    let mut masks = Secrets::default();
    masks.add("a credential", "fixture'credential");
    for (raw, expected) in [
        (r"rg 'fixture'\''credential'", "Search ‹secret›"),
        (r#"/bin/bash -lc 'echo fixture'"'"'credential'"#, "echo ‹secret›"),
    ] {
        assert_eq!(display(raw, None, &masks).0, expected);
    }
}

fn masked_stream() -> StreamState {
    let mut secrets = Secrets::default();
    secrets.add("a credential", SECRET);
    StreamState { masks: Arc::new(secrets), ..StreamState::default() }
}

// fac-968: a secret in a shell step's command or in Claude's description shows masked in every stream.
#[test]
fn every_stream_masks_known_secrets_in_shell_steps() {
    let raw = format!("rg {SECRET}");
    let label = "Search ‹secret›";
    let shown = "rg ‹secret›";
    let tool = |command: &str, description: Option<&str>| {
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Bash",
            "input":{"command":command,"description":description}}]}})
    };
    let app_server = (|st, line| appserver::read_line(st, line, 0)) as fn(&mut StreamState, &str);
    let cli_events = [
        (
            app_server,
            json!({"method":"item/started","params":{"item":{"id":"1","type":"commandExecution","command":raw}}}),
            label,
            shown,
        ),
        (
            app_server,
            json!({"method":"item/completed","params":{"item":{"id":"1","type":"commandExecution","command":raw,"exitCode":0}}}),
            label,
            shown,
        ),
        (
            codex::read_line,
            json!({"type":"item.completed","item":{"type":"command_execution","id":"1","command":raw}}),
            label,
            shown,
        ),
        (
            agy::read_line,
            json!({"event":"step_update","step_update":{"step_type":"tool","step_index":1,"tool_info":{"parameters":{"CommandLine":raw}}}}),
            label,
            shown,
        ),
        (claude::read_line, tool(&raw, None), label, shown),
        (claude::read_line, tool("git status", Some(&format!("Check {SECRET}"))), "Check ‹secret›", "git status"),
    ];
    for (read, event, label, shown) in cli_events {
        let mut st = masked_stream();
        read(&mut st, &event.to_string());
        let view = turn::turn_of(&st, &Default::default());
        assert_eq!(view.steps.len(), 1, "{event}");
        assert_eq!(view.steps[0].words, label, "{event}");
        assert_eq!(view.steps[0].command.as_ref().map(|c| c.text.as_str()), Some(shown), "{event}");
    }
}

// fac-968: masking comes before the label's and the command's cuts, so neither keeps a secret's start.
#[test]
fn a_secret_at_either_cut_leaves_no_prefix() {
    let start = &SECRET[..4];
    let (_, command) = display(&format!("{}{SECRET}", "a".repeat(turn::DETAIL_MAX - 4)), None, &masked_stream().masks);
    let command = command.unwrap();
    assert!(command.cut && !command.text.contains(start), "{}", &command.text[turn::DETAIL_MAX - 8..]);
    let description = format!("{}{SECRET}", "x".repeat(95));
    let event = json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Bash",
        "input":{"command":"git status","description":description}}]}});
    let mut st = masked_stream();
    claude::read_line(&mut st, &event.to_string());
    let words = &turn::turn_of(&st, &Default::default()).steps[0].words;
    assert_eq!(words.chars().count(), 100);
    assert!(!words.contains(start), "{words}");
}
