// fac-25: an unwalled seat's settings deny it the access file and ssh.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mork_engine::cli::{ContextReport, StreamState, agy, claude, codex};
use mork_engine::jobs::context::Context;
use mork_engine::paths::Home;
use mork_types::config::{Cli, Config, Effort, OPUS, SOL, Seat};
use mork_types::{AgentKey, JobId};
use serde_json::json;

fn config(extra: &str) -> Config {
    mork_engine::config::parse(&format!("[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n{extra}")).unwrap()
}

fn claude_seat(cfg: &Config, name: &str) -> Seat {
    cfg.seat(name, Cli::Claude, OPUS.into(), "Opus".into(), Effort::High)
}

fn assert_unwalled_hooks(settings: &serde_json::Value) {
    assert!(settings.get("permissions").is_none());
    let hooks = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(hooks.len(), 2);
    for (group, matcher, command) in
        [(&hooks[0], "Agent", "claude-agent-hook"), (&hooks[1], "Read|Grep|Glob|Bash", "claude-path-hook")]
    {
        assert_eq!(group["matcher"], matcher);
        let handler = &group["hooks"][0];
        assert_eq!(handler["type"], "command");
        assert!(handler["command"].as_str().unwrap().ends_with(command));
        assert_eq!(handler["onFailure"], "block");
    }
}

// fac-25: an unwalled seat's settings carry its deny list, every turn of it; a walled seat's don't.
#[test]
fn fac_25_an_unwalled_seats_settings_deny_access_md_and_ssh() {
    let schema = json!({"type": "object"});
    let researcher = claude_seat(&config("[seats.researcher]\nwall = \"none\"\n"), "researcher");
    assert_eq!(researcher.wall, mork_types::config::Wall::None);
    for resume in [false, true] {
        let argv = claude::argv(&researcher, "uuid-1", resume, &schema, claude::Dirs::default(), None, Some(200_000));
        assert_eq!(argv[argv.iter().position(|a| a == "--permission-mode").unwrap() + 1], "bypassPermissions");
        let i = argv.iter().position(|a| a == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&argv[i + 1]).unwrap();
        assert_unwalled_hooks(&settings);
        assert_eq!(settings["attribution"]["sessionUrl"], false);
        assert_eq!(settings["enabledPlugins"]["cc-plugin-privacy@builtin"], false);
    }
    let walled = claude_seat(&config(""), "researcher");
    let argv = claude::argv(&walled, "uuid-1", false, &schema, claude::Dirs::default(), None, Some(200_000));
    let mut settings: serde_json::Value = serde_json::from_str(argv.last().unwrap()).unwrap();
    assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(settings["hooks"]["PreToolUse"][0]["matcher"], "Agent");
    assert_eq!(settings["hooks"]["PreToolUse"][0]["hooks"][0]["onFailure"], "block");
    let blocked = &argv[argv.iter().position(|a| a == "--disallowedTools").unwrap() + 1];
    assert!(blocked.split(',').any(|tool| tool == "Agent"));
    assert_eq!(settings["enabledPlugins"]["cc-plugin-privacy@builtin"], false);
    assert!(settings.as_object_mut().unwrap().remove("hooks").is_some());
    assert_eq!(settings, serde_json::from_str::<serde_json::Value>(claude::SETTINGS).unwrap());
    let foreman = "[seats.foreman]\nwall = \"none\"\nadvisor = \"claude-fable-5-1\"\n";
    let unwalled = claude_seat(&config(foreman), "foreman");
    let argv = claude::argv(&unwalled, "uuid-1", false, &schema, claude::Dirs::default(), None, Some(200_000));
    let settings: serde_json::Value = serde_json::from_str(argv.last().unwrap()).unwrap();
    assert_eq!(settings["advisorModel"], "claude-fable-5-1");
    // A seat on the Fable model gets the same Agent hook command, with no model flag.
    let fable = cfg_seat_fable(&config(""));
    let argv = claude::argv(&fable, "uuid-1", false, &schema, claude::Dirs::default(), None, Some(200_000));
    let settings: serde_json::Value = serde_json::from_str(argv.last().unwrap()).unwrap();
    let command = settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
    assert!(command.ends_with("claude-agent-hook"), "{command}");
}

fn cfg_seat_fable(cfg: &Config) -> Seat {
    cfg.seat("researcher", Cli::Claude, "claude-fable-5-2".into(), "Fable".into(), Effort::High)
}

#[test]
fn claude_seat_env_disables_deferred_tool_resume_after_overrides() {
    let key = "CLAUDE_CODE_DISABLE_DEFERRED_TOOL_RESUME";
    let mut cfg = config("");
    cfg.mork.env.insert(key.into(), "0".into());
    let mut seat = claude_seat(&cfg, "foreman");
    seat.env.insert(key.into(), "0".into());
    let ctx = Context::new(Home::new("/tmp/f"), cfg, "/bin/f".into(), BTreeMap::new());
    let env = |seat| ctx.env(&JobId::new("j"), &AgentKey::new("foreman"), seat, &[], Path::new("/tmp/f/io"));
    assert_eq!(env(Some(&seat))[key], "1");
    assert_eq!(env(None)[key], "0");
}

#[test]
fn fac_681_context_cap_passes_autocompact_to_claude_and_env_to_agy() {
    let schema = json!({"type": "object"});
    let claude_seat = claude_seat(&config(""), "foreman");
    let capped = claude::argv(&claude_seat, "uuid-1", false, &schema, claude::Dirs::default(), None, Some(200_000));
    let i = capped.iter().position(|a| a == "--autocompact").expect("capped claude argv carries --autocompact");
    assert_eq!(capped[i + 1], "200000");

    let uncapped = claude::argv(&claude_seat, "uuid-1", false, &schema, claude::Dirs::default(), None, None);
    assert!(!uncapped.iter().any(|a| a == "--autocompact"), "disabled cap omits --autocompact: {uncapped:?}");

    let job = JobId::new("job-1");
    let owner = AgentKey::new("fac-681/foreman");
    let agy_cfg = config("");
    let agy_seat = agy_cfg.seat("foreman", Cli::Agy, "gemini-4-neon".into(), "Neon".into(), Effort::High);
    let ctx = Context::new(Home::new(PathBuf::from("/tmp/f")), agy_cfg, PathBuf::from("/bin/f"), BTreeMap::new());
    let env = ctx.env(&job, &owner, Some(&agy_seat), &[], Path::new("/tmp/f/io"));
    assert_eq!(env.get("AGY_CLI_AUTO_COMPACT_OVERRIDE").map(String::as_str), Some("200000"));

    let disabled_cfg =
        mork_engine::config::parse("[mork]\nproject = \"f\"\ncontext_cap = 0\n[git]\nauthor = \"A <a@b>\"\n").unwrap();
    let ctx = Context::new(Home::new(PathBuf::from("/tmp/f")), disabled_cfg, PathBuf::from("/bin/f"), BTreeMap::new());
    let env = ctx.env(&job, &owner, Some(&agy_seat), &[], Path::new("/tmp/f/io"));
    assert!(!env.contains_key("AGY_CLI_AUTO_COMPACT_OVERRIDE"));
}

fn agy_step(st: &mut StreamState, conv: &str, idx: u64, kind: &str, usage: Option<(u64, u64, u64)>) {
    let mut step = json!({"conversation_id": conv, "step_index": idx, "state": "DONE", "step_type": kind});
    if let Some((input, cache, output)) = usage {
        step["usage"] = json!({"input_tokens": input, "cache_read_tokens": cache, "output_tokens": output});
    }
    agy::read_line(st, &json!({"event": "step_update", "step_update": step}).to_string());
}

#[test]
fn fac_681_agy_stream_tracks_main_context_compaction_and_ignores_subagents() {
    let mut st = StreamState::default();
    let init = json!({"event": "init", "conversation_id": "conv-main", "init": {"model": "gemini-4-neon-high"}});
    agy::read_line(&mut st, &init.to_string());

    // Pre-compaction call updates answered and live context.
    agy_step(&mut st, "conv-main", 1, "agent_response", Some((10_000, 170_000, 500)));
    assert!(st.answered && !st.compacted);
    assert_eq!(
        st.context,
        Some(ContextReport { used: 180_500, window: None, model: Some("gemini-4-neon-high".into()) })
    );

    // Subagent events never overwrite parent context or mark parent compaction.
    agy_step(&mut st, "conv-sub", 0, "checkpoint", Some((500, 0, 50)));
    agy_step(&mut st, "conv-sub", 1, "agent_response", Some((1_200, 0, 100)));
    assert!(!st.compacted);
    assert_eq!(st.context.as_ref().map(|c| c.used), Some(180_500));

    // Main checkpoint marks compaction without replacing context with the summarizer's usage.
    agy_step(&mut st, "conv-main", 2, "checkpoint", Some((9_000, 170_000, 300)));
    assert!(st.compacted);
    assert_eq!(st.context.as_ref().map(|c| c.used), Some(180_500));

    // Post-compaction agent_response updates live context to the smaller size.
    agy_step(&mut st, "conv-main", 3, "agent_response", Some((12_000, 0, 200)));
    assert_eq!(st.context.as_ref().map(|c| c.used), Some(12_200));

    // A resumed call answered in a different conversation clears session signals in settle().
    let argv: Vec<String> = ["agy", "--conversation", "conv-expected"].into_iter().map(str::to_owned).collect();
    agy::settle(&argv, &mut st, "");
    assert!(!st.answered && !st.compacted && st.context.is_none());
    assert!(matches!(st.result, Some(Err(_))));
}

#[test]
fn fac_692_codex_argv_disables_unused_instructions_and_features() {
    let seat = config("").seat("foreman", Cli::Codex, SOL.into(), "Sol".into(), Effort::High);
    let expected = [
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
    ];
    let cases = [
        codex::argv(&seat, None, "/tmp/io", &[], &[], None, None),
        codex::argv(&seat, Some("thread-1"), "/tmp/io", &[], &[], None, None),
        codex::app_server_argv(&seat, &[], None, None),
    ];
    for argv in cases {
        for setting in expected {
            assert!(argv.windows(2).any(|w| w[0] == "-c" && w[1] == setting), "missing -c {setting} in {argv:?}");
        }
    }
}

#[test]
fn codex_launches_override_the_window_and_full_context_compaction_limit_when_capped() {
    let mut cfg = config("");
    let seat = cfg.seat("foreman", Cli::Codex, SOL.into(), "Sol".into(), Effort::High);
    let settings = [
        ("model_context_window", "444445"),
        ("model_auto_compact_token_limit", "400000"),
        ("model_auto_compact_token_limit_scope", "\"total\""),
    ];
    for cap in [400_000, 0] {
        cfg.mork.context_cap = cap;
        let active = cfg.mork.context_cap();
        for argv in [
            codex::argv(&seat, None, "/tmp/io", &[], &[], None, active),
            codex::argv(&seat, Some("thread-1"), "/tmp/io", &[], &[], None, active),
            codex::app_server_argv(&seat, &[], None, active),
        ] {
            for (key, value) in settings {
                let prefix = format!("{key}=");
                let actual =
                    argv.windows(2).filter(|args| args[0] == "-c").find_map(|args| args[1].strip_prefix(&prefix));
                assert_eq!(actual, (cap > 0).then_some(value), "{key} at cap {cap}: {argv:?}");
            }
        }
    }
}

// fac-835: agy's quota stop, in its stderr or its result, becomes a reached `limit` row of its model's bucket.
#[test]
fn an_agy_quota_stop_becomes_a_reached_limit_row_of_its_bucket() {
    let argv = |model: &str| -> Vec<String> { ["agy", "--model", model].into_iter().map(str::to_owned).collect() };
    let stderr = r#"AGY_ERROR {"error": {"code": 429, "status": "RESOURCE_EXHAUSTED", "details": [{"reset_time": "2026-12-01T12:00:00Z"}]}}"#;
    let mut st = StreamState::default();
    agy::settle(&argv("gemini-4-neon-high"), &mut st, stderr);
    let w = agy::limit_window(&argv("gemini-4-neon-high"), &st).unwrap();
    assert_eq!((w.bucket.as_str(), w.window.as_str(), w.reached), ("account", "limit", true));
    assert_eq!((w.resets_at, w.percent, w.account), (Some(1_796_126_400), None, None));

    let mut st = StreamState::default();
    let result = json!({"event": "result", "result": {"status": "ERROR", "error": {"code": 429}}});
    agy::read_line(&mut st, &result.to_string());
    agy::settle(&argv("claude-opus-5-5-high"), &mut st, "");
    let w = agy::limit_window(&argv("claude-opus-5-5-high"), &st).unwrap();
    assert_eq!((w.bucket.as_str(), w.resets_at, w.reached), ("3p", None, true));

    assert!(agy::limit_window(&argv("gemini-4-neon-high"), &StreamState::default()).is_none());
}

fn agy_argv(conversation: Option<&str>) -> Vec<String> {
    let resume = conversation.map(|c| ["--conversation", c]);
    ["agy", "--model", "gemini-4-neon-high"]
        .into_iter()
        .chain(resume.into_iter().flatten())
        .map(str::to_owned)
        .collect()
}

// agy 1.5.21's result for a conversation it can't find, as its stream gives it.
fn agy_not_found(conversation: &str) -> String {
    let usage = json!({"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0, "cache_read_tokens": 0});
    let error = format!("conversation \"{conversation}\" not found");
    let result = json!({"conversation_id": conversation, "status": "ERROR", "response": "", "error": error,
        "usage": usage, "finished_reason": "error"});
    json!({"event": "result", "result": result}).to_string()
}

fn agy_settled(argv: &[String], lines: &[String], stderr: &str) -> StreamState {
    let mut st = StreamState::default();
    for line in lines {
        agy::read_line(&mut st, line);
    }
    agy::settle(argv, &mut st, stderr);
    st
}

const AGY_LOST: &str = "agy found no conversation `conv-1`";

// fac-861: agy 1.5.20+ exits non-zero on a resume it can't find; settle names the session lost, whatever quota it met.
#[test]
fn an_agy_resume_not_found_fails_as_a_lost_session() {
    let argv = agy_argv(Some("conv-1"));
    for stderr in ["error: conversation \"conv-1\" not found\n", ""] {
        let st = agy_settled(&argv, &[agy_not_found("conv-1")], stderr);
        assert_eq!(st.result, Some(Err(AGY_LOST.to_owned())), "stderr {stderr:?}");
        assert!(st.token_totals.is_empty() && st.thread.is_none() && !st.session_started);
        assert!(st.limit_rejected.is_none() && agy::limit_window(&argv, &st).is_none());
    }

    let stderr = "AGY_ERROR {\"error\": {\"code\": 429}}\nerror: conversation \"conv-1\" not found\n";
    let st = agy_settled(&argv, &[], stderr);
    assert_eq!(st.result, Some(Err(AGY_LOST.to_owned())));
    assert!(st.limit_rejected.is_none() && agy::limit_window(&argv, &st).is_none());
}

// fac-861: an unresumed turn, an answered one or another conversation's error keeps its own end.
#[test]
fn agy_settle_leaves_other_ends_their_own_words() {
    let stderr = "error: conversation \"conv-1\" not found\n";
    let own = |id: &str| Some(Err(format!("conversation \"{id}\" not found")));
    let st = agy_settled(&agy_argv(None), &[agy_not_found("conv-1")], stderr);
    assert_eq!(st.result, own("conv-1"));
    let st = agy_settled(&agy_argv(Some("conv-1")), &[agy_not_found("other")], "");
    assert_eq!(st.result, own("other"));

    let answered = json!({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE"}});
    let st = agy_settled(&agy_argv(Some("conv-1")), &[answered.to_string(), agy_not_found("conv-1")], stderr);
    assert_eq!(st.result, own("conv-1"));
    let success =
        json!({"event": "result", "result": {"status": "SUCCESS", "structured_output": {"outcome": "working"}}});
    let st = agy_settled(&agy_argv(Some("conv-1")), &[success.to_string()], stderr);
    assert_eq!(st.result, Some(Ok(json!({"outcome": "working"}))));

    // Before 1.5.20, agy answered a lost resume in a new conversation.
    let init = json!({"event": "init", "conversation_id": "conv-2"});
    let st = agy_settled(&agy_argv(Some("conv-1")), &[init.to_string()], "");
    assert_eq!(st.result, Some(Err(format!("{AGY_LOST}: it answered in a new one, `conv-2`"))));
    assert!(st.thread.is_none());
}

// fac-875: a folder bound elsewhere is still at the clone's wall folder when that path leads to it on the host: a
// linked checks checkout, as git names it, and a toolchain listed through a link to that path.
#[test]
fn fac_875_a_folder_the_clones_wall_folder_leads_to_on_the_host_overlaps_it() {
    let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let root = temp.join(format!("mork-test-overlap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for dir in ["checks", "clone", "work", "shown", "tools"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let at = root.join("work/f");
    std::os::unix::fs::symlink(root.join("checks"), &at).unwrap();
    std::os::unix::fs::symlink("../work/f", root.join("shown/link")).unwrap();
    let s = |rel: &str| root.join(rel).display().to_string();
    let overlap = |folder: &str| {
        let places = mork_engine::jobs::wall::WallPlaces {
            agent_home: s("home"),
            run_dir: s("run"),
            read_only: vec![s(folder)],
            clone_at: Some((s("clone"), at.display().to_string())),
            ..Default::default()
        };
        mork_engine::jobs::wall::overlap(&places)
    };
    let found = [overlap("checks"), overlap("shown/link"), overlap("tools")];
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(found, [Some(s("checks")), Some(s("shown/link")), None]);
}

#[test]
fn fac_946_a_home_also_listed_read_only_is_bound_read_only() {
    use mork_types::job::Mount;
    let home = "/mork/agent-home".to_owned();
    let mut places = mork_engine::jobs::wall::WallPlaces {
        agent_home: home.clone(),
        run_dir: "/mork/run".to_owned(),
        ..Default::default()
    };
    let of = |p: &mork_engine::jobs::wall::WallPlaces| {
        let mounts = mork_engine::jobs::wall::mounts(p);
        let at_home = |m: &&Mount| matches!(m, Mount::Ro { path } | Mount::Rw { path } if *path == home);
        mounts.iter().filter(at_home).cloned().collect::<Vec<_>>()
    };
    assert_eq!(of(&places), [Mount::Rw { path: home.clone() }]);
    places.read_only.push(home.clone());
    assert_eq!(of(&places), [Mount::Ro { path: home.clone() }], "a wall that writes nothing");
}

#[test]
fn gemini_helium_argv_selection_and_limit_window() {
    use mork_types::cost::Selection;

    let cfg = config("");
    for (effort, suffix) in
        [(Effort::Low, "low"), (Effort::Medium, "medium"), (Effort::High, "high"), (Effort::Xhigh, "xhigh")]
    {
        let seat = cfg.seat("builder", Cli::Agy, "gemini-helium".into(), "Helium (Gemini)".into(), effort);
        let argv = agy::argv(&seat, None, "/io");
        let model_arg = &argv[argv.iter().position(|a| a == "--model").unwrap() + 1];
        assert_eq!(model_arg, &format!("gemini-helium-{suffix}"));
        assert_eq!(
            Selection::from_argv(&argv),
            Some(Selection { cli: Cli::Agy, model: "gemini-helium".into(), effort })
        );
    }

    let bad: Vec<String> = ["agy", "--model", "gemini-helium-minimal"].into_iter().map(str::to_owned).collect();
    assert_eq!(Selection::from_argv(&bad), None);

    let argv: Vec<String> = ["agy", "--model", "gemini-helium-xhigh"].into_iter().map(str::to_owned).collect();
    let stderr = r#"AGY_ERROR {"error": {"code": 429, "status": "RESOURCE_EXHAUSTED"}}"#;
    let mut st = StreamState::default();
    agy::settle(&argv, &mut st, stderr);
    let w = agy::limit_window(&argv, &st).unwrap();
    assert_eq!((w.bucket.as_str(), w.reached), ("account", true));
}

const EXACT_ENTITY_404: &str = "NOT_FOUND (code 404): Requested entity was not found.";

fn agy_result_line(result: serde_json::Value) -> String {
    json!({"event": "result", "result": result}).to_string()
}

#[test]
fn agy_entity_not_found_matches_only_exact_first_terminal_result() {
    let argv = agy_argv(Some("conv-1"));
    for reason in [Some(json!("error")), Some(serde_json::Value::Null), None] {
        let mut r = json!({"status": "ERROR", "error": EXACT_ENTITY_404});
        if let Some(reason) = reason {
            r["finished_reason"] = reason;
        }
        let st = agy_settled(&argv, &[agy_result_line(r.clone())], "");
        assert!(st.entity_not_found, "expected match for {r}");
        assert_eq!(st.result, Some(Err(EXACT_ENTITY_404.to_owned())));
    }

    let ok_first = agy_result_line(json!({"status": "SUCCESS", "structured_output": {"outcome": "working"}}));
    let exact_line = agy_result_line(json!({"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": "error"}));
    let other_err = agy_result_line(json!({"status": "ERROR", "error": "other", "finished_reason": "error"}));
    let st = agy_settled(&argv, &[ok_first, exact_line.clone()], "");
    assert!(!st.entity_not_found, "second result after SUCCESS must not match");
    let st = agy_settled(&argv, &[exact_line.clone(), other_err], "");
    assert!(st.entity_not_found, "first matching result must hold over later result");

    // Near misses in result fields and top-level fallbacks must not qualify.
    let near_misses = [
        json!({"event": "result", "result": {"status": "SUCCESS", "error": EXACT_ENTITY_404, "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "error", "error": EXACT_ENTITY_404, "finished_reason": "error"}}),
        json!({"event": "result", "result": {"error": EXACT_ENTITY_404, "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": format!("{EXACT_ENTITY_404} "), "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": format!("prefix {EXACT_ENTITY_404}"), "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": "404 Not Found", "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": "conversation \"conv-1\" not found", "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": {"code": 404, "message": "Requested entity was not found."}, "finished_reason": "error"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": "print_timeout"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": "other"}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": ""}}),
        json!({"event": "result", "result": {"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": 1}}),
        json!({"event": "result", "status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": "error", "result": {}}),
        json!({"event": "step_update", "step_update": {"step_type": "tool", "step_index": 1, "state": "DONE", "tool_info": {"error": EXACT_ENTITY_404}}}),
        json!({"event": "step_update", "step_update": {"step_type": "agent_response", "state": "DONE", "text": EXACT_ENTITY_404}}),
    ];
    for ev in near_misses {
        let st = agy_settled(&argv, &[ev.to_string()], EXACT_ENTITY_404);
        assert!(!st.entity_not_found, "unexpected match for {ev}");
    }

    // Stderr alone never triggers the flag, while non-matching stderr leaves a matching result flagged.
    let st = agy_settled(&argv, &[], EXACT_ENTITY_404);
    assert!(!st.entity_not_found);
}

#[test]
fn agy_entity_not_found_clears_on_lost_conversation_keeps_quota_and_excludes_other_clis() {
    let argv = agy_argv(Some("conv-1"));
    let exact_line = agy_result_line(json!({"status": "ERROR", "error": EXACT_ENTITY_404, "finished_reason": "error"}));

    // A wrong-thread init or stderr resume-not-found marks the conversation lost and clears the retry flag.
    let wrong_init = json!({"event": "init", "conversation_id": "conv-2"}).to_string();
    let st = agy_settled(&argv, &[wrong_init, exact_line.clone()], "");
    assert!(!st.entity_not_found && matches!(st.result, Some(Err(_))));
    let st = agy_settled(&argv, std::slice::from_ref(&exact_line), "error: conversation \"conv-1\" not found\n");
    assert!(!st.entity_not_found && st.result == Some(Err(AGY_LOST.to_owned())));

    // Stderr quota error sets limit_rejected alongside entity_not_found so core quota handling wins.
    let stderr = "AGY_ERROR {\"error\": {\"code\": 429, \"status\": \"RESOURCE_EXHAUSTED\"}}\n";
    let st = agy_settled(&argv, std::slice::from_ref(&exact_line), stderr);
    assert!(st.entity_not_found && st.limit_rejected.is_some());

    // Other CLI parsers never set entity_not_found even when fed the exact error text.
    let mut claude_st = StreamState::default();
    claude::read_line(
        &mut claude_st,
        &json!({"type": "result", "is_error": true, "result": EXACT_ENTITY_404}).to_string(),
    );
    assert!(!claude_st.entity_not_found);
    let mut codex_st = StreamState::default();
    codex::read_line(
        &mut codex_st,
        &json!({"type": "turn.failed", "error": {"message": EXACT_ENTITY_404}}).to_string(),
    );
    assert!(!codex_st.entity_not_found);
    let mut app_st = StreamState::default();
    mork_engine::cli::appserver::read_line(
        &mut app_st,
        &json!({"method": "turn/completed", "params": {"turn": {"status": "failed", "error": {"message": EXACT_ENTITY_404}}}}).to_string(),
        0,
    );
    assert!(!app_st.entity_not_found);
}

#[test]
fn claude_56_launch_resume_argv_and_cost_parsing() {
    let cfg = config("");
    let schema = json!({"type": "object"});
    for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
        for effort in Effort::ALL {
            let seat = cfg.seat("builder", Cli::Claude, model.into(), model.into(), effort);
            for resume in [false, true] {
                let argv = claude::argv(&seat, "sess-56", resume, &schema, claude::Dirs::default(), None, None);
                let flag = if resume { "--resume" } else { "--session-id" };
                assert!(argv.windows(2).any(|w| w[0] == flag && w[1] == "sess-56"), "{argv:?}");
                assert!(argv.windows(2).any(|w| w[0] == "--model" && w[1] == model), "{argv:?}");
                assert!(argv.windows(2).any(|w| w[0] == "--effort" && w[1] == effort.as_str()), "{argv:?}");
                let sel = mork_types::cost::Selection::from_argv(&argv).unwrap();
                assert_eq!((sel.cli, sel.model.as_str(), sel.effort), (Cli::Claude, model, effort));
            }
        }
        let mut st = StreamState::default();
        let ev = json!({
            "type": "result",
            "session_id": "sess-56",
            "total_cost_usd": 1.25,
            "structured_output": {"ok": true},
            "modelUsage": {model: {"contextWindow": 1_000_000, "inputTokens": 10, "outputTokens": 5}}
        });
        claude::read_line(&mut st, &ev.to_string());
        assert_eq!(st.cost_usd, Some(1.25));
        assert_eq!(st.windows.get(model).copied(), Some(1_000_000));
    }
}
