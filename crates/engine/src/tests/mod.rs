use mork_types::config::{Effort, MISTRAL_5_0_FLASH, MISTRAL_5_FLASH};
use serde_json::{Value, json};

use crate::bitbucket::parse as bb;
use crate::cli::vibe_confirm::{self, Confirming, Expected, Step};
use crate::cli::{claude, codex, command, turn};
use crate::door::redact::{self, Redactor};
use crate::git::mirror;
use crate::github::parse as gh;
use crate::secrets::Secrets;

mod door_mysql;
mod rooms;

const HEAD: &str = "head2222";
const OLD_HEAD: &str = "head1111";
const APPROVER_UUID: &str = "{00000000-0000-0000-0000-0000000000a1}";
const APPROVER_AID: &str = "aid-approver-1";
const APPROVER_NICK: &str = "reviewer-alpha";
const OTHER_UUID: &str = "{00000000-0000-0000-0000-0000000000b2}";

const TOK_A: &str = "inv_tok_alpha_91";
const TOK_B: &str = "inv_tok_bravo_42";
const TOK_QUOTED: &str = "inv\"tok\\char_77";
const TOK_TSV: &str = "inv\0tok_nul_33";

const VIBE_SESSION: &str = "Sess-One";
const VIBE_MODEL: &str = "model-alpha";

fn secrets_with(pairs: &[(&str, &str)]) -> Secrets {
    let mut s = Secrets::default();
    for (kind, value) in pairs {
        s.add(kind, value);
    }
    s
}

fn redactor_with(values: &[&str]) -> Redactor {
    let mut r = Redactor::default();
    for v in values {
        r.add(v);
    }
    r
}

fn bb_update(date: &str, hash: &str) -> Value {
    json!({"update": {"date": date, "source": {"commit": {"hash": hash}}}})
}

fn bb_approval(date: &str, user: Value) -> Value {
    json!({"approval": {"date": date, "user": user}})
}

fn bb_pr(participants: Value) -> Value {
    json!({"participants": participants})
}

fn gh_review(login: &str, state: &str, commit: &str) -> Value {
    json!({"user": {"login": login}, "state": state, "commit_id": commit})
}

fn expected_vibe() -> Expected {
    Expected { session: VIBE_SESSION.into(), model: VIBE_MODEL.into(), effort: Effort::High }
}

fn ready_reply(id: u64, ready: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"ready": ready}})
}

fn read_reply(id: u64, session: &str, model: &str, effort: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "ready": true,
            "sessionLog": {"sessionId": session},
            "runtime": {"config": {"activeModel": {"name": model, "thinking": effort}}},
        }
    })
}

fn rpc_id(raw: &str) -> (u64, Value) {
    let v: Value = serde_json::from_str(raw).unwrap();
    (v["id"].as_u64().unwrap(), v)
}

#[test]
fn bitbucket_approves_matches_configured_account_ids_only() {
    let pr = |user| bb_pr(json!([{"approved": true, "user": user}]));
    assert!(bb::approves(&pr(json!({"uuid": APPROVER_UUID})), APPROVER_UUID));
    assert!(bb::approves(&pr(json!({"account_id": APPROVER_AID})), APPROVER_AID));
    assert!(bb::approves(&pr(json!({"nickname": APPROVER_NICK})), APPROVER_NICK));
    assert!(!bb::approves(&pr(json!({"uuid": OTHER_UUID})), APPROVER_UUID));
    assert!(!bb::approves(&pr(json!({"display_name": APPROVER_NICK})), APPROVER_NICK));
}

#[test]
fn bitbucket_withdrawn_approval_fails_even_when_activity_holds() {
    let act = json!({"values": [
        bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
        bb_update("2027-01-01T01:00:00Z", HEAD),
    ]});
    let withdrawn = bb_pr(json!([{"approved": false, "user": {"uuid": APPROVER_UUID}}]));
    assert!(bb::approved_on(&act, APPROVER_UUID, HEAD));
    assert!(!bb::approves(&withdrawn, APPROVER_UUID));
    assert!(!bb::approves(&bb_pr(json!([])), APPROVER_UUID));
}

#[test]
fn bitbucket_approved_on_requires_current_head_and_later_approval() {
    let other_approved = json!({"values": [
        bb_approval("2027-01-01T03:00:00Z", json!({"uuid": OTHER_UUID})),
        bb_update("2027-01-01T01:00:00Z", HEAD),
    ]});
    assert!(!bb::approved_on(&other_approved, APPROVER_UUID, HEAD));

    let older_commit = json!({"values": [
        bb_update("2027-01-01T03:00:00Z", HEAD),
        bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
        bb_update("2027-01-01T01:00:00Z", OLD_HEAD),
    ]});
    assert!(!bb::approved_on(&older_commit, APPROVER_UUID, HEAD));

    let lagging_activity = json!({"values": [
        bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
        bb_update("2027-01-01T01:00:00Z", OLD_HEAD),
    ]});
    assert!(!bb::approved_on(&lagging_activity, APPROVER_UUID, HEAD));

    let same_head_reupdate = json!({"values": [
        bb_update("2027-01-01T03:00:00Z", HEAD),
        bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
        bb_update("2027-01-01T01:00:00Z", HEAD),
    ]});
    assert!(bb::approved_on(&same_head_reupdate, APPROVER_UUID, HEAD));
}

#[test]
fn bitbucket_missing_or_unexpected_fields_never_approve() {
    let bad_prs = [
        json!({}),
        json!({"participants": "not-an-array"}),
        bb_pr(json!([{"approved": "true", "user": {"uuid": APPROVER_UUID}}])),
        bb_pr(json!([{"approved": 1, "user": {"uuid": APPROVER_UUID}}])),
        bb_pr(json!([{"user": {"uuid": APPROVER_UUID}}])),
        bb_pr(json!([{"approved": true}])),
        bb_pr(json!([{"approved": true, "user": {"uuid": 123}}])),
    ];
    for pr in bad_prs {
        assert!(!bb::approves(&pr, APPROVER_UUID), "unexpected pass for {pr}");
    }

    let bad_acts = [
        json!({}),
        json!({"values": "not-an-array"}),
        json!({"values": [bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID}))]}),
        json!({"values": [
            bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
            {"update": {"source": {"commit": {"hash": HEAD}}}},
        ]}),
        json!({"values": [
            bb_approval("2027-01-01T02:00:00Z", json!({"uuid": APPROVER_UUID})),
            {"update": {"date": "2027-01-01T01:00:00Z", "source": {}}},
        ]}),
        json!({"values": [
            {"approval": {"date": "2027-01-01T02:00:00Z"}},
            bb_update("2027-01-01T01:00:00Z", HEAD),
        ]}),
        json!({"values": [
            {"approval": {"user": {"uuid": APPROVER_UUID}}},
            bb_update("2027-01-01T01:00:00Z", HEAD),
        ]}),
        json!({"values": [
            {"approval": {"date": 123, "user": {"uuid": APPROVER_UUID}}},
            bb_update("2027-01-01T01:00:00Z", HEAD),
        ]}),
    ];
    for act in bad_acts {
        assert!(!bb::approved_on(&act, APPROVER_UUID, HEAD), "unexpected pass for {act}");
    }
}

#[test]
fn github_approved_tracks_last_deciding_review_of_account() {
    let ok = [gh_review("Approver", "APPROVED", HEAD)];
    assert!(gh::approved(&ok, "approver", HEAD));

    let noise_after = [
        gh_review("approver", "APPROVED", HEAD),
        gh_review("approver", "COMMENTED", HEAD),
        gh_review("approver", "PENDING", HEAD),
    ];
    assert!(gh::approved(&noise_after, "approver", HEAD));

    assert!(!gh::approved(&[gh_review("other", "APPROVED", HEAD)], "approver", HEAD));
    assert!(!gh::approved(&[gh_review("approver", "APPROVED", OLD_HEAD)], "approver", HEAD));

    let dismissed = [gh_review("approver", "APPROVED", HEAD), gh_review("approver", "DISMISSED", HEAD)];
    assert!(!gh::approved(&dismissed, "approver", HEAD));

    let requested = [gh_review("approver", "APPROVED", HEAD), gh_review("approver", "CHANGES_REQUESTED", HEAD)];
    assert!(!gh::approved(&requested, "approver", HEAD));

    let reapproved = [
        gh_review("approver", "APPROVED", OLD_HEAD),
        gh_review("approver", "CHANGES_REQUESTED", OLD_HEAD),
        gh_review("approver", "APPROVED", HEAD),
    ];
    assert!(gh::approved(&reapproved, "approver", HEAD));
}

#[test]
fn github_missing_or_unexpected_review_fields_never_approve() {
    let authorless = [
        json!({"state": "APPROVED", "commit_id": HEAD}),
        json!({"user": {"login": 42}, "state": "APPROVED", "commit_id": HEAD}),
    ];
    for r in authorless {
        assert!(!gh::approved(&[r], "approver", HEAD));
    }

    // A review without an author is skipped as nobody's.
    let authorless_after = [gh_review("approver", "APPROVED", HEAD), json!({"state": "DISMISSED", "commit_id": HEAD})];
    assert!(gh::approved(&authorless_after, "approver", HEAD));

    let invalid = [
        json!({"user": {"login": "approver"}, "commit_id": HEAD}),
        json!({"user": {"login": "approver"}, "state": true, "commit_id": HEAD}),
        json!({"user": {"login": "approver"}, "state": "APPROVE_MAYBE", "commit_id": HEAD}),
        json!({"user": {"login": "approver"}, "state": "APPROVED"}),
        json!({"user": {"login": "approver"}, "state": "APPROVED", "commit_id": 99}),
    ];
    for r in invalid {
        let after_valid = [gh_review("approver", "APPROVED", HEAD), r.clone()];
        assert!(!gh::approved(&[r.clone()], "approver", HEAD), "unexpected pass for {r}");
        assert!(!gh::approved(&after_valid, "approver", HEAD), "failed to supersede on {r}");
    }
}

#[test]
fn cli_command_display_masks_labels_descriptions_and_cut_details() {
    let masks = secrets_with(&[("token", TOK_A), ("short", "1234567")]);
    let (label, view) = command::display(&format!("rg {TOK_A} src"), None, &masks);
    let view = view.unwrap();
    assert_eq!(label, "Search ‹secret› in src");
    assert_eq!(view.text, "rg ‹secret› src");
    assert!(!view.cut);

    let (desc_label, _) = command::display("ls src", Some(&format!("check {TOK_A}")), &masks);
    assert_eq!(desc_label, "check ‹secret›");

    let (short_label, _) = command::display("echo 1234567", None, &masks);
    assert_eq!(short_label, "echo 1234567");

    let pad = "a".repeat(turn::DETAIL_MAX - 18);
    let raw = format!("echo {pad} {TOK_A} tail");
    assert!(raw.len() > turn::DETAIL_MAX);
    let (cut_label, cut_view) = command::display(&raw, None, &masks);
    let cut_view = cut_view.unwrap();
    assert!(cut_view.cut);
    assert!(cut_label.contains("‹secret›"));
    assert!(cut_view.text.contains("‹secret›"));
    for part in [&TOK_A[..8], &TOK_A[8..]] {
        assert!(!cut_label.contains(part));
        assert!(!cut_view.text.contains(part));
    }
}

#[test]
fn cli_claude_and_codex_words_mask_searches_and_cut_paths() {
    let masks = secrets_with(&[("token", TOK_A), ("other", TOK_B)]);
    let folder = "/work/proj";
    let home = "/home/user";

    let grep = claude::tool_words("Grep", &json!({"pattern": TOK_A}), folder, home, &masks);
    assert_eq!(grep, "Searched for `‹secret›`");

    let web = codex::step_words(&json!({"type": "web_search", "query": TOK_B}), folder, home, &masks);
    assert_eq!(web, "Searched the web for ‹secret›");

    let long_path = format!("{folder}/{}/{TOK_A}/{}", "p".repeat(20), "s".repeat(50));
    let read = claude::tool_words("Read", &json!({"file_path": long_path}), folder, home, &masks);
    assert!(read.starts_with("Read …‹secret›/"));
    assert!(!read.contains(&TOK_A[8..]));
    assert!(!read.contains(&TOK_A[..8]));

    let change = json!({"type": "file_change", "changes": [{"path": long_path}]});
    let changed = codex::step_words(&change, folder, home, &masks);
    assert!(changed.starts_with("Changed …‹secret›/"));
    assert!(!changed.contains(&TOK_A[8..]));
    assert!(!changed.contains(&TOK_A[..8]));
}

#[test]
fn door_mask_text_handles_escapes_cuts_depth_and_ordinary_text() {
    let r = redactor_with(&[TOK_A, TOK_QUOTED]);
    assert_eq!(r.mask_text(&format!("k={TOK_A}"), false), format!("k={}", redact::MASK));
    assert_eq!(r.mask_text(&format!("k={}", &TOK_A[..3]), true), format!("k={}", redact::MASK));
    assert_eq!(r.mask_text(&format!("k={}", &TOK_A[..2]), true), format!("k={}", &TOK_A[..2]));
    assert_eq!(r.mask_text(&format!("k={}", &TOK_A[..3]), false), format!("k={}", &TOK_A[..3]));

    assert_eq!(r.mask_text(r"k=\u0069nv_tok_alpha_91", false), format!("k={}", redact::MASK));
    assert_eq!(r.mask_text(r"k=\\u0069nv_tok_alpha_91", false), format!("k={}", redact::MASK));
    assert_eq!(r.mask_text(r#"k=inv\"tok\\char_77"#, false), format!("k={}", redact::MASK));
    assert_eq!(r.mask_text(r"k=inv_tok\u00", true), format!("k={}", redact::MASK));

    let mut deep = r"\u0069".to_owned();
    for _ in 0..16 {
        deep = deep.replace('\\', r"\\");
    }
    assert_eq!(r.mask_text(&format!("{deep}nv_tok_alpha_91"), false), "‹withheld: escaped too deeply to check›");

    let ordinary = r"plain text C:\dir\file";
    assert_eq!(r.mask_text(ordinary, false), ordinary);
    assert_eq!(r.mask_text(ordinary, true), ordinary);
}

#[test]
fn door_mask_json_hides_values_keys_escapes_and_ndjson_cut_lines() {
    let r = redactor_with(&[TOK_A, TOK_B, TOK_QUOTED]);
    let doc = format!(
        r#"{{ "{TOK_A}": "keep", "esc": "\u0069nv_tok_alpha_91", "q": "inv\"tok\\char_77", "n": 42, "ok": true, "x": null }}"#
    );
    let masked: Value = serde_json::from_str(&r.mask_json(&doc)).unwrap();
    assert_eq!(masked[redact::MASK], "keep");
    assert!(masked.get(TOK_A).is_none());
    assert_eq!(masked["esc"], redact::MASK);
    assert_eq!(masked["q"], redact::MASK);
    assert_eq!(masked["n"], 42);
    assert_eq!(masked["ok"], true);
    assert_eq!(masked["x"], Value::Null);

    let ndjson = format!("{{\"tok\": \"{TOK_A}\"}}\ntrail {}", &TOK_B[..4]);
    let out = r.mask_json(&ndjson);
    let mut lines = out.lines();
    let first: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(first["tok"], redact::MASK);
    assert_eq!(lines.next().unwrap(), format!("trail {}", redact::MASK));

    let ordinary = r#"{"a": 1, "b": "hello\\world"}"#;
    let parsed: Value = serde_json::from_str(&r.mask_json(ordinary)).unwrap();
    assert_eq!(parsed, serde_json::from_str::<Value>(ordinary).unwrap());
}

#[test]
fn door_mask_tsv_preserves_boundaries_and_cuts_only_last_cell() {
    let r = redactor_with(&[TOK_A, TOK_B, TOK_TSV]);
    let (cut_a, cut_b) = (&TOK_A[..3], &TOK_B[..3]);
    let tsv = format!("{TOK_A}\tpre\\t\\n\\u0069nv_tok_alpha_91\t{cut_a}\n{cut_b}\tinv\\0tok_nul_33\t{cut_b}");
    let masked = r.mask_tsv(&tsv, true);
    let rows: Vec<Vec<&str>> = masked.split('\n').map(|row| row.split('\t').collect()).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], vec![redact::MASK, &format!("pre\\t\\n{}", redact::MASK), cut_a]);
    assert_eq!(rows[1], vec![cut_b, redact::MASK, redact::MASK]);

    let uncut = r.mask_tsv(&tsv, false);
    assert!(uncut.ends_with(cut_b));
}

#[test]
fn patch_secret_reports_added_lines_only_with_commit_file_and_line() {
    let secrets = secrets_with(&[("test token", TOK_A), ("other token", TOK_B)]);
    let added = format!(
        "commit aaa111\n+++ b/src/cfg.rs\n@@ -1,2 +1,2 @@\n-old\n ctx\n+new\n@@ -10,0 +12,3 @@\n+first\n+second\n+{TOK_A}\n"
    );
    let hit = mirror::patch_secret(&added, "fallback", &secrets).unwrap();
    assert_eq!(hit, "test token, in src/cfg.rs:14 (commit aaa111)");
    assert!(!hit.contains(TOK_A));

    let multi_commit = format!(
        "commit aaa111\n+++ b/src/first.rs\n@@ -1,2 +1,2 @@\n-old_a\n ctx_a\n+new_a\n\
         commit bbb222\n+++ b/src/{TOK_B}.rs\n@@ -2,2 +4,3 @@\n-old_b\n ctx_b\n+ok\n+++ {TOK_A}\n"
    );
    let hit2 = mirror::patch_secret(&multi_commit, "fallback", &secrets).unwrap();
    assert_eq!(hit2, "test token, in src/‹secret›.rs:6 (commit bbb222)");
    assert!(!hit2.contains(TOK_A));
    assert!(!hit2.contains(TOK_B));

    let fallback = format!("+++ b/src/a.rs\n@@ -0,0 +1,1 @@\n+{TOK_A}\n");
    assert_eq!(
        mirror::patch_secret(&fallback, "fallback", &secrets).as_deref(),
        Some("test token, in src/a.rs:1 (commit fallback)")
    );

    let removed_and_ctx = format!("commit ccc333\n+++ b/src/{TOK_A}.rs\n@@ -1,2 +1,2 @@\n-{TOK_A}\n {TOK_A}\n+clean\n");
    assert_eq!(mirror::patch_secret(&removed_and_ctx, "fallback", &secrets), None);
}

#[test]
fn vibe_verify_init_and_opened_enforce_oidc_session_model_and_effort() {
    assert!(vibe_confirm::verify_init(&json!({"id": 1, "result": {"cliAuthMechanism": "oidc"}})).is_ok());
    assert!(vibe_confirm::verify_init(&json!({"id": 1, "result": {}})).is_err());
    assert!(vibe_confirm::verify_init(&json!({"id": 1, "result": {"cliAuthMechanism": "api_key"}})).is_err());
    assert!(vibe_confirm::verify_init(&json!({"id": 1, "error": {"message": "boom"}})).is_err());

    let exp = expected_vibe();
    let open = |session: Value| json!({"id": 2, "result": {"state": {"session": session}}});
    assert_eq!(
        vibe_confirm::opened(&exp, &open(json!({"id": "sess-one", "model": VIBE_MODEL, "reasoningEffort": "high"}))),
        Ok("sess-one".into())
    );
    assert!(vibe_confirm::opened(&exp, &open(json!({"id": "sess-one"}))).is_ok());

    let flash = Expected { session: VIBE_SESSION.into(), model: MISTRAL_5_FLASH.into(), effort: Effort::Max };
    assert!(
        vibe_confirm::opened(
            &flash,
            &open(json!({"id": VIBE_SESSION, "model": MISTRAL_5_0_FLASH, "reasoningEffort": "max"}))
        )
        .is_ok()
    );

    let bad = [
        json!({"id": 2, "error": {"message": "no"}}),
        json!({"id": 2, "result": {}}),
        open(json!({})),
        open(json!({"id": "other-session"})),
        open(json!({"id": VIBE_SESSION, "model": "other-model"})),
        open(json!({"id": VIBE_SESSION, "reasoningEffort": "low"})),
        open(json!({"id": VIBE_SESSION, "status": {"type": "archived"}})),
        open(json!({"id": VIBE_SESSION, "readOnlyReason": "locked"})),
    ];
    for ev in bad {
        assert!(vibe_confirm::opened(&exp, &ev).is_err(), "unexpected ok for {ev}");
    }
}

#[test]
fn vibe_confirming_confirms_open_session_from_two_replies_without_update() {
    let exp = expected_vibe();
    let (mut c, req) = Confirming::start(VIBE_SESSION);
    let (id, body) = rpc_id(&req);
    assert_eq!(id, 6);
    assert_eq!(body["method"], "session/ready/wait");
    assert_eq!(body["params"]["sessionId"], VIBE_SESSION);
    assert_eq!(body["params"]["modelCatalog"], true);

    assert_eq!(c.reply(&exp, &ready_reply(99, json!(true))), Step::Wait);
    assert_eq!(c.reply(&exp, &json!({"result": {"ready": true}})), Step::Wait);
    assert_eq!(c.updated(&json!({"sessionId": VIBE_SESSION})), Step::Wait);

    let Step::Ask(read_req) = c.reply(&exp, &ready_reply(6, json!(true))) else { panic!("expected read") };
    let (rid, rbody) = rpc_id(&read_req);
    assert_eq!(rid, 10);
    assert_eq!(rbody["method"], "runtime/read");
    assert_eq!(c.reply(&exp, &ready_reply(6, json!(true))), Step::Wait);

    let ok = read_reply(10, "sess-one", VIBE_MODEL, "high");
    assert_eq!(c.reply(&exp, &ok), Step::Confirmed(VIBE_MODEL.into()));
    assert_eq!(c.reply(&exp, &ok), Step::Wait);
    assert_eq!(c.updated(&json!({"sessionId": VIBE_SESSION})), Step::Wait);
}

#[test]
fn vibe_confirming_refuses_bad_replies_and_corrects_once_with_cued_update() {
    let exp = expected_vibe();
    for bad in
        [ready_reply(6, json!(false)), json!({"id": 6, "result": {}}), json!({"id": 6, "error": {"message": "failed"}})]
    {
        let (mut c, _) = Confirming::start(VIBE_SESSION);
        assert!(matches!(c.reply(&exp, &bad), Step::Refused(_)), "expected refused for {bad}");
    }

    for bad_read in [
        json!({"id": 10, "result": {"ready": false, "sessionLog": {"sessionId": VIBE_SESSION}}}),
        json!({"id": 10, "result": {"ready": true, "runtime": {"config": {"activeModel": {"name": VIBE_MODEL, "thinking": "high"}}}}}),
        read_reply(10, "other-session", VIBE_MODEL, "high"),
        json!({"id": 10, "result": {"ready": true, "sessionLog": {"sessionId": VIBE_SESSION}, "runtime": {"config": {"activeModel": {"thinking": "high"}}}}}),
        json!({"id": 10, "result": {"ready": true, "sessionLog": {"sessionId": VIBE_SESSION}, "runtime": {"config": {"activeModel": {"name": VIBE_MODEL}}}}}),
    ] {
        let (mut c, _) = Confirming::start(VIBE_SESSION);
        assert!(matches!(c.reply(&exp, &ready_reply(6, json!(true))), Step::Ask(_)));
        assert!(matches!(c.reply(&exp, &bad_read), Step::Refused(_)), "expected refused for {bad_read}");
    }

    let (mut c, _) = Confirming::start(VIBE_SESSION);
    assert!(matches!(c.reply(&exp, &ready_reply(6, json!(true))), Step::Ask(_)));
    let Step::Ask(fix) = c.reply(&exp, &read_reply(10, VIBE_SESSION, "wrong-model", "low")) else {
        panic!("expected config/model/write")
    };
    let (fid, fbody) = rpc_id(&fix);
    assert_eq!(fid, 5);
    assert_eq!(fbody["method"], "config/model/write");
    assert_eq!(fbody["params"]["modelAlias"], VIBE_MODEL);
    assert_eq!(fbody["params"]["reasoningEffort"], "high");
    assert_eq!(fbody["params"]["sessionOnly"], true);
    assert!(c.mismatch().is_some());

    let Step::Ask(r2) = c.reply(&exp, &json!({"id": 5, "error": {"message": "ignored"}})) else {
        panic!("expected second read")
    };
    assert_eq!(rpc_id(&r2).0, 11);
    assert_eq!(c.updated(&json!({"sessionId": "other-session"})), Step::Wait);
    assert_eq!(c.reply(&exp, &read_reply(11, VIBE_SESSION, "wrong-model", "high")), Step::Wait);

    let Step::Ask(r3) = c.updated(&json!({"sessionId": VIBE_SESSION})) else { panic!("expected cued read") };
    assert_eq!(rpc_id(&r3).0, 12);
    assert_eq!(c.updated(&json!({"sessionId": VIBE_SESSION})), Step::Wait);
    let Step::Ask(r4) = c.reply(&exp, &read_reply(12, VIBE_SESSION, VIBE_MODEL, "low")) else {
        panic!("expected follow-up read after in-flight update")
    };
    assert_eq!(rpc_id(&r4).0, 13);
    assert_eq!(c.reply(&exp, &read_reply(13, VIBE_SESSION, VIBE_MODEL, "high")), Step::Confirmed(VIBE_MODEL.into()));
}

#[test]
fn each_seats_score_rows_stand_together_from_the_highest_elo_down() {
    let table: Value = serde_json::from_str(include_str!("../choice/scores.json")).unwrap();
    let rows: Vec<_> =
        table["scores"].as_array().unwrap().iter().map(|r| (&r["seat"], r["elo"].as_f64().unwrap())).collect();
    let seats: std::collections::BTreeSet<_> = rows.iter().map(|(seat, _)| seat.as_str().unwrap()).collect();
    // The first of two rows that tie is chosen, so a row out of place changes which model a seat gets.
    let blocks: Vec<_> = rows.chunk_by(|a, b| a.0 == b.0).collect();
    assert_eq!(blocks.len(), seats.len(), "a seat's rows are split");
    for block in blocks {
        assert!(block.is_sorted_by(|a, b| a.1 >= b.1), "{} rises in Elo", block[0].0);
    }
}
