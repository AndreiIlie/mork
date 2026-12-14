// Local composer actions answer on the WebSocket without reaching the operator socket.

use mork_types::Command;
use mork_types::catalog::{CATALOG, slash_fields};
use mork_types::input::{self, Parsed};
use mork_types::protocol::{ComposerAction, ComposerRequest, ErrorBody, ErrorCode, MAX_LINE};
use serde_json::json;

pub(super) enum Destination {
    Socket(String),
    Browser(String),
}

pub(super) fn route(text: String) -> Destination {
    let Ok(req) = serde_json::from_str::<ComposerRequest>(&text) else { return Destination::Socket(text) };
    let draft = req.composer;
    let id = req.id;
    let refuse = |code, message: String| {
        Destination::Browser(json!({"id": id, "err": ErrorBody::new(code, message)}).to_string())
    };
    let parsed = input::submission(&draft.text, &draft.images, &draft.context, draft.now)
        .unwrap_or_else(|note| Parsed::Note(note.into()));
    let action = match parsed {
        Parsed::Send(Command::Watch { .. }) => {
            return refuse(ErrorCode::Refused, "Use `mork ctl watch` in a terminal to watch a place.".into());
        }
        Parsed::Send(cmd) => {
            let line = json!({"id": id, "cmd": whole(cmd)}).to_string();
            if line.len() > MAX_LINE {
                return refuse(ErrorCode::TooLarge, "the line is over 1 MiB".into());
            }
            return Destination::Socket(line);
        }
        Parsed::Open(card) => {
            if let Some(note) = input::open_refusal(&card) {
                return refuse(ErrorCode::Invalid, note);
            }
            ComposerAction::Open { card }
        }
        Parsed::Help => ComposerAction::Help { commands: help() },
        Parsed::Usage(_) => ComposerAction::Usage,
        Parsed::Note(message) => return refuse(ErrorCode::Invalid, message),
        Parsed::Nothing => return Destination::Browser(json!({"id": id, "ok": {}}).to_string()),
    };
    Destination::Browser(json!({"id": id, "ok": {"composer": action}}).to_string())
}

// The window merges a typed history's page into its view, which draws whole messages (fac-897).
fn whole(cmd: Command) -> Command {
    match cmd {
        Command::History { place, before, count, turns, .. } => {
            Command::History { place, before, count, turns, full: Some(true) }
        }
        other => other,
    }
}

fn help() -> Vec<(String, String)> {
    let mut commands: Vec<_> = CATALOG
        .iter()
        .filter(|spec| !spec.faults_only && !matches!(spec.name, "usage" | "watch"))
        .map(|spec| (format!("/{}", spec.name), slash_fields(spec)))
        .collect();
    commands.sort_unstable();
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use mork_types::catalog::{CommandSpec, Field, FieldType};
    use serde_json::{Map, Value};
    use std::collections::BTreeSet;

    fn frame(text: &str, now: bool, images: &[&str]) -> Destination {
        route(
            json!({"id": 7, "composer": {"text": text, "now": now, "images": images,
            "context": {"place": "ex-1/spec", "card": "ex-1", "to": "planner"}}})
            .to_string(),
        )
    }

    fn sent(text: &str, now: bool, images: &[&str]) -> Value {
        let Destination::Socket(line) = frame(text, now, images) else { panic!("expected an engine command") };
        serde_json::from_str(&line).unwrap()
    }

    fn local(text: &str, now: bool) -> Value {
        let Destination::Browser(line) = frame(text, now, &[]) else { panic!("expected a browser response") };
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], 7);
        answer
    }

    fn field_value(field: &Field) -> Value {
        match field.name {
            "agent" => json!("ex-1/foreman"),
            "card" | "place" => json!("ex-1"),
            "role" => json!("researcher"),
            "mode" => json!("full"),
            "fault" => json!("builder"),
            "section" => json!("notes"),
            "kind" => json!("smell"),
            "delivery" => json!("queued"),
            "change" => json!({"section":"mork","project":null,"fields":{}}),
            _ => match field.ty {
                FieldType::Str | FieldType::StrOrList => json!(format!("sample {}", field.name)),
                FieldType::U64 | FieldType::Pick => json!(3),
                FieldType::Bool => json!(true),
                FieldType::StrList => json!(["ex-2", "ex-3"]),
                FieldType::Object => json!({}),
            },
        }
    }

    fn sample(spec: &CommandSpec, with_optional: bool) -> (Vec<String>, Value) {
        let mut fields = Map::new();
        let mut args = Vec::new();
        for field in spec.fields.iter().filter(|f| with_optional || !f.optional) {
            let value = if (spec.name, field.name) == ("say", "kind") { json!("request") } else { field_value(field) };
            args.push(format!("--{}", field.name));
            if field.ty != FieldType::Bool {
                args.push(value.as_str().map_or_else(|| value.to_string(), str::to_owned));
            }
            assert!(fields.insert(field.name.to_owned(), value).is_none(), "{} has a duplicate field", spec.name);
        }
        (args, json!({spec.name: fields}))
    }

    fn console_matches(spec: &CommandSpec, args: &[String], expected: &Value) {
        let words = args.iter().map(|arg| format!("'{arg}'")).collect::<Vec<_>>().join(" ");
        let text = format!("/{} {words}", spec.name);
        let destination = route(
            json!({"id":7,"composer":{"text":text,"now":false,"images":[],
                "context":{"place":"main","card":null,"to":""}}})
            .to_string(),
        );
        let (socket, line) = match destination {
            Destination::Socket(line) => (true, line),
            Destination::Browser(line) => (false, line),
        };
        let frame: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(frame["id"], 7, "{text}");
        match (spec.name, socket) {
            ("usage", false) => assert_eq!(frame["ok"]["composer"], json!({"action":"usage"})),
            ("watch", false) => assert_eq!(frame["err"]["code"], "refused"),
            (_, false) if spec.faults_only => assert_eq!(frame["err"]["code"], "invalid"),
            (_, true) if !spec.faults_only && !matches!(spec.name, "watch" | "usage") => {
                let mut expected = expected.clone();
                if spec.name == "history" {
                    expected["history"]["full"] = json!(true);
                }
                assert_eq!(frame["cmd"], expected, "{text}");
                assert!(Command::parse(&frame["cmd"], false).is_ok(), "{text}: {frame}");
            }
            _ => panic!("unexpected Console result for {text}: {frame}"),
        }
    }

    #[test]
    fn catalog_commands_match_flags_serde_and_console() {
        let mut names = BTreeSet::new();
        for spec in CATALOG {
            assert!(names.insert(spec.name), "duplicate command {}", spec.name);
            for with_optional in [false, true] {
                let (args, expected) = sample(spec, with_optional);
                let cli = mork_types::words::command(spec, &args).unwrap_or_else(|e| panic!("{}: {e}", spec.name));
                assert_eq!(cli, expected, "CLI for {}", spec.name);
                let cmd = Command::parse(&cli, true).unwrap_or_else(|e| panic!("{}: {e:?}", spec.name));
                assert_eq!(cmd.name(), spec.name);
                assert_eq!(serde_json::to_value(cmd).unwrap(), expected, "Serde for {}", spec.name);
                console_matches(spec, &args, &expected);
            }
        }
    }

    #[test]
    fn messages_and_images_keep_their_destination_and_delivery() {
        assert_eq!(
            sent(" @foreman  hello ", true, &["a"]),
            json!({"id":7,"cmd":{"say":{
            "place":"ex-1/spec","to":"foreman","text":"hello","images":["a"],"delivery":"now"}}})
        );
        assert_eq!(
            sent("", false, &["a"])["cmd"]["say"],
            json!({"place":"ex-1/spec","to":"planner","text":"","images":["a"]})
        );
    }

    #[test]
    fn draft_answers_only_the_displayed_seat() {
        for (text, bound) in
            [("Yes", true), ("@builder Yes", true), ("@ex-1/builder Yes", true), ("@researcher-1 Hello", false)]
        {
            let context = json!({"place": "ex-1", "card": "ex-1", "to": "builder", "ask": "ex-1/answer/2"});
            let draft = json!({"id": 7, "composer": {"context": context, "text": text, "images": [], "now": true}});
            let Destination::Socket(line) = route(draft.to_string()) else { panic!("expected say") };
            let frame: Value = serde_json::from_str(&line).unwrap();
            let say = &frame["cmd"]["say"];
            assert_eq!(say["ask"].as_str(), bound.then_some("ex-1/answer/2"));
            assert_eq!(say["delivery"], "now");
        }
    }

    #[test]
    fn slash_commands_keep_native_defaults_quoting_and_integer_precision() {
        assert_eq!(
            sent("/answer 18446744073709551615 'two words'", false, &["a"]),
            json!({"id":7,"cmd":{
            "answer":{"card":"ex-1","n":u64::MAX,"text":"two words"}}})
        );
        assert_eq!(sent("/say hello", false, &[])["cmd"]["say"], json!({"place":"ex-1/spec","text":"hello"}));
        assert_eq!(
            sent("/approve ex-2 --ask ex-2/approve-brief/1", false, &[])["cmd"]["approve"],
            json!({"card":"ex-2","ask":"ex-2/approve-brief/1"})
        );
        assert_eq!(sent("/approve ex-2", false, &[])["cmd"]["approve"], json!({"card":"ex-2"}));
        assert_eq!(
            sent("/stance codex save --until-reset", false, &[])["cmd"]["stance"],
            json!({"pool":"codex","stance":"save","until-reset":true})
        );
    }

    #[test]
    fn slash_commands_preserve_branch_review_targets() {
        let card = "branch-my-team.example.com-fix-header";
        assert_eq!(
            sent(&format!("/close {card} 'Review withdrawn'"), false, &[])["cmd"]["close"],
            json!({"card":card,"why":"Review withdrawn"})
        );
        assert_eq!(sent(&format!("/stop {card}"), false, &[])["cmd"]["stop"], json!({"card":card}));
        let place = format!("{card}/foreman/dm");
        assert_eq!(sent(&format!("/history {place}"), false, &[])["cmd"]["history"]["place"], place);
        assert_eq!(
            sent("/close 'Review withdrawn'", false, &[])["cmd"]["close"],
            json!({"card":"ex-1","why":"Review withdrawn"})
        );
        assert_eq!(
            sent(&format!("/close --why '{card} was withdrawn'"), false, &[])["cmd"]["close"],
            json!({"card":"ex-1","why":format!("{card} was withdrawn")})
        );
    }

    #[test]
    fn ambiguous_branch_review_close_stays_in_the_composer() {
        for (text, reason) in [
            ("/close branch-ex-topic", "needs `why`"),
            ("/close branch-ex Review withdrawn", "is not a branch-review card ID"),
            ("/close Branch-ex-topic Review withdrawn", "is not a branch-review card ID"),
            ("/close branch-ex-topic/foreman/dm Review withdrawn", "is not a branch-review card ID"),
        ] {
            let error = &local(text, false)["err"];
            assert_eq!(error["code"], "invalid");
            assert!(error["message"].as_str().unwrap().contains(reason));
        }
    }

    #[test]
    fn typed_watch_leaves_the_browsers_subscription_alone() {
        for text in ["/watch", "/watch main", "/watch screen ex-1 --tail 20 --full"] {
            let error = &local(text, false)["err"];
            assert_eq!(error["code"], "refused");
            assert!(error["message"].as_str().unwrap().contains("mork ctl watch"));
        }
        let watch = r#"{"id":1,"cmd":{"watch":{"places":["screen","ex-1"],"tail":100,"full":true}}}"#;
        assert!(matches!(route(watch.into()), Destination::Socket(line) if line == watch));
    }

    #[test]
    fn navigation_help_and_errors_answer_without_dispatching() {
        assert_eq!(local("/open ex-2", false)["ok"]["composer"], json!({"action":"open","card":"ex-2"}));
        assert_eq!(local("/usage", false)["ok"]["composer"], json!({"action":"usage"}));
        let help = local("/help", false);
        let commands = help["ok"]["composer"]["commands"].as_array().unwrap();
        assert!(commands.contains(&json!(["/approve", "<card> [--ask <ask>]"])));
        assert!(!commands.iter().any(|row| row[0] == "/watch"));
        assert!(!commands.iter().any(|row| row[0] == "/debug.sleep"));
        for (text, now) in [
            ("/demo", true),
            ("/open", false),
            ("/open ex-1/challenge", false),
            ("/say 'hi", false),
            ("@ ", false),
            ("@foreman", false),
            ("/debug.sleep 2", false),
        ] {
            assert_eq!(local(text, now)["err"]["code"], "invalid");
        }
        let original = r#"{"id":5,"cmd":{"status":{}}}"#;
        assert!(matches!(route(original.to_owned()), Destination::Socket(line) if line == original));
    }
}
