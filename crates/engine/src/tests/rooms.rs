use mork_core::decide::{Ctx, Event, decide};
use mork_core::state::{Change, State};
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::Config;
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::reply::Role;
use mork_types::state::{Agent, Sender};
use mork_types::{AgentKey, Command};
use serde_json::{Value, json};

use crate::runtime::rooms::answer;
use crate::secrets::Secrets;
use crate::store::Store;

const SECRET: &str = "made-up-token-5150";

struct World {
    store: Store,
    state: State,
    config: Config,
    masks: Secrets,
    now: i64,
    // What the PA's stand-in started.
    started: Vec<String>,
}

fn project(name: &str) -> Value {
    json!({"repo": format!("/{name}"), "base": "main", "board": {"kind": "markdown", "path": format!("/board-{name}")},
           "container": {"image": name}})
}

fn orch(project: &str) -> Sender {
    Sender::Orchestrator(project.into())
}

impl World {
    fn new() -> Self {
        let projects = json!({"app": project("app"), "site": project("site"), "other": project("other")});
        let config = json!({"mork": {}, "git": {"author": "Test <test@example.invalid>"}, "projects": projects});
        let store = Store::in_memory();
        let mut w = Self {
            state: store.load().unwrap(),
            store,
            config: serde_json::from_value(config).unwrap(),
            masks: super::secrets_with(&[("token", SECRET)]),
            now: 1000,
            started: vec![],
        };
        w.op(json!({"room.open": {"room": "r", "title": "Planning", "projects": ["app", "site"]}}));
        w
    }

    fn ask(&mut self, from: &Sender, cmd: Value) -> Result<Value, ErrorBody> {
        self.now += 1;
        let cmd = Command::parse(&cmd).unwrap();
        let name = cmd.name();
        answer(&self.store, &mut self.state, &self.config, &self.masks, (from, &cmd), self.now)
            .map(|v| v[&name].clone())
    }

    #[track_caller]
    fn op(&mut self, cmd: Value) -> Value {
        self.ask(&Sender::Operator, cmd).unwrap()
    }

    #[track_caller]
    fn pa(&mut self, cmd: Value) -> Value {
        self.ask(&orch("app"), cmd).unwrap()
    }

    // The stand-in starts a request only on the answer that hands it over.
    fn take(&mut self, request: &str) -> Result<Value, ErrorBody> {
        let taken = self.ask(&orch("app"), json!({"room.take": {"room": "r", "request": request}}))?;
        self.started.push(request.to_owned());
        Ok(taken)
    }

    fn reopen(&mut self) {
        self.state = self.store.load().unwrap();
    }

    #[track_caller]
    fn rows(&mut self, list: &str) -> Vec<Value> {
        let page = self.op(json!({"room.show": {"room": "r", "list": list}}));
        page["rows"].as_array().unwrap().clone()
    }

    fn event(&mut self, event: Event) {
        self.now += 1;
        let d = decide(
            &self.state,
            &event,
            Ctx {
                now: self.now,
                config: &self.config,
                unavailable_ports: &Default::default(),
                checkout_refused: None,
                claude_accounts: &Default::default(),
                vibe_status: &Default::default(),
                reservation_costs: None,
                scores: &Default::default(),
            },
        );
        assert!(!matches!(d.answer, Some(Err(_))), "{:?}", d.answer);
        self.store.commit(&d.changes, &d.journal, self.now).unwrap();
        self.state.commit(&d.changes);
    }

    fn put(&mut self, changes: &[Change]) {
        self.store.commit(changes, &[], self.now).unwrap();
        self.state.commit(changes);
    }

    fn live_card(&mut self, id: &str, project: &str) {
        let mut card = Card::new(id.into(), project, "Title", Mode::Full, 1, self.now);
        card.stage = Stage::Build;
        self.put(&[Change::PutCard(Box::new(card))]);
    }
}

fn send(id: &str, text: &str) -> Value {
    json!({"room.send": {"room": "r", "message": id, "text": text}})
}

fn with(mut cmd: Value, more: Value) -> Value {
    let body = cmd.as_object_mut().unwrap().values_mut().next().unwrap();
    for (k, v) in more.as_object().unwrap() {
        body[k] = v.clone();
    }
    cmd
}

fn draft(base: u64, text: &str) -> Value {
    json!({"room.draft": {"room": "r", "base": base, "text": text}})
}

fn end(request: &str, outcome: &str) -> Value {
    json!({"room.end": {"room": "r", "outcome": outcome, "requests": [request]}})
}

fn ids(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[test]
fn a_send_repeated_after_a_lost_answer_is_accepted_and_started_once() {
    let mut w = World::new();
    w.op(draft(0, "Ship it"));
    let first = with(send("m1", "Ship it"), json!({"draft": 1, "project": "site"}));
    let accepted = w.op(first.clone());
    assert_eq!(accepted["draft"], json!({"revision": 2, "cleared": true}));
    assert_eq!((&accepted["state"], &accepted["repeated"]), (&json!("saved"), &json!(false)));

    w.reopen();
    assert_eq!(w.op(first.clone())["repeated"], true);
    assert_eq!(w.take("m1").unwrap()["request"]["project"], "site");
    w.reopen();
    let repeated = w.op(first.clone());
    assert_eq!((&repeated["state"], &repeated["draft"]), (&json!("handed"), &accepted["draft"]));
    let again = w.take("m1").unwrap_err();
    assert!(again.code == ErrorCode::Refused && again.message.contains("unknown"), "{again:?}");
    assert_eq!(w.started, ["m1"]);
    assert_eq!(ids(&w.rows("messages")), ["m1"]);

    for changed in [
        with(first.clone(), json!({"text": "Ship it now"})),
        with(first.clone(), json!({"project": "app"})),
        with(first.clone(), json!({"draft": 2})),
        with(first.clone(), json!({"references": [{"project": "app", "card": "app-1", "finding": 2}]})),
        with(first, json!({"quotes": [{"message": "m0", "text": "q"}]})),
    ] {
        assert_eq!(w.ask(&Sender::Operator, changed).unwrap_err().code, ErrorCode::Invalid);
    }
    w.op(send("m2", "Ship it"));
    w.take("m2").unwrap();
    assert_eq!(w.started, ["m1", "m2"]);
    assert_eq!(ids(&w.rows("messages")), ["m1", "m2"]);
}

#[test]
fn a_late_save_neither_brings_back_sent_words_nor_replaces_newer_ones() {
    let mut w = World::new();
    assert_eq!(w.op(draft(0, "one"))["revision"], 1);
    assert_eq!(w.op(draft(0, "one"))["revision"], 1, "a save whose answer was lost");
    w.op(with(send("m1", "one"), json!({"draft": 1})));
    for late in [draft(0, "one"), draft(1, "one more"), draft(0, ""), draft(9, "ahead")] {
        let e = w.ask(&Sender::Operator, late).unwrap_err();
        assert!(e.message.contains("revision 2"), "{}", e.message);
    }
    w.reopen();
    let cleared = &w.rows("drafts")[0];
    assert_eq!((&cleared["text"], &cleared["cleared_by"]), (&json!(""), &json!("m1")));

    assert_eq!(w.op(draft(2, "two"))["revision"], 3);
    let sent = w.op(with(send("m2", "one"), json!({"draft": 1})));
    assert_eq!(sent["draft"], json!({"revision": 3, "cleared": false}));
    w.take("m1").unwrap();
    w.pa(json!({"room.reply": {"room": "r", "message": "a1", "text": "Done", "requests": ["m1"]}}));
    w.ask(&Sender::Operator, draft(1, "one")).unwrap_err();
    let kept = &w.rows("drafts")[0];
    assert_eq!((&kept["text"], &kept["revision"]), (&json!("two"), &json!(3)));
}

#[test]
fn a_first_save_later_than_its_send_is_refused() {
    let mut w = World::new();
    w.op(json!({"room.point": {"room": "r", "point": "p1", "text": "Keep it?"}}));
    for (id, slot) in [("m1", json!({})), ("m2", json!({"point": "p1"}))] {
        let sent = w.op(with(with(send(id, "one"), slot.clone()), json!({"draft": 0})));
        assert_eq!(sent["draft"], json!({"revision": 1, "cleared": true}));
        w.reopen();
        w.ask(&Sender::Operator, with(draft(0, "one"), slot)).unwrap_err();
        assert!(w.rows("drafts").iter().all(|d| d["text"] == ""));
    }
}

#[test]
fn an_outcome_is_final_and_comes_only_from_a_report() {
    let mut w = World::new();
    for id in ["m1", "m2", "m3"] {
        w.op(send(id, "Go"));
    }
    assert_eq!(w.ask(&orch("app"), end("m1", "completed")).unwrap_err().code, ErrorCode::Refused);
    w.take("m1").unwrap();
    assert_eq!(w.take("m2").unwrap()["unknown"], json!(["m1"]));
    w.reopen();
    assert_eq!(ids(&w.rows("requests")), ["m1", "m2", "m3"]);
    assert_eq!(w.rows("messages")[0]["state"], "handed");

    let some = json!({"room.end": {"room": "r", "outcome": "completed", "requests": ["m1", "m3"]}});
    w.ask(&orch("app"), some).unwrap_err();
    assert_eq!(w.rows("messages")[0]["state"], "handed");

    w.pa(end("m1", "completed"));
    w.ask(&orch("site"), end("m2", "interrupted")).unwrap();
    w.pa(end("m2", "interrupted"));
    w.ask(&orch("app"), end("m2", "completed")).unwrap_err();
    w.take("m2").unwrap_err();
    w.reopen();
    let states: Vec<_> = w.rows("messages").iter().map(|m| m["state"].clone()).collect();
    assert_eq!(states, ["completed", "interrupted", "saved"]);
    assert_eq!(w.op(send("m2", "Go"))["state"], "interrupted");
    assert_eq!(w.started, ["m1", "m2"]);
}

// One conversation on two projects, with everything the operator had open when his window closed.
fn busy() -> World {
    let mut w = World::new();
    w.live_card("app-1", "app");
    w.live_card("site-1", "site");
    let key = AgentKey::new("app-1/builder");
    let agent = json!({"key": key, "seat": "builder", "role": Role::Builder, "place": "app-1", "session": null,
        "session_started": false, "status": {"state": "idle"}, "owed": null, "seen": 0, "seen_before": 0,
        "wake_after": false, "paused": false, "last_prompt": null, "not_before": null, "costs": {}, "window": null,
        "context": null, "fresh": null});
    w.put(&[Change::PutAgent(serde_json::from_value::<Agent>(agent).unwrap())]);

    w.op(with(send("m1", "How is the app?"), json!({"project": "app"})));
    w.op(with(send("m2", "And the site?"), json!({"project": "site"})));
    w.op(send("m3", "What is next?"));
    w.take("m1").unwrap();
    w.pa(json!({"room.reply": {"room": "r", "message": "a1", "text": "It builds.", "requests": ["m1"]}}));
    w.pa(json!({"room.point": {"room": "r", "point": "p1", "text": "Keep the old page?", "project": "site",
                "source": {"is": "card", "card": "site-1"}}}));
    w.op(with(
        draft(0, "Look at this again"),
        json!({"selection": {"start": 5, "end": 12, "direction": "backward"},
               "quotes": [{"message": "a1", "text": "It builds."}],
               "references": [{"project": "app", "card": "app-1", "finding": 3}]}),
    ));
    w.op(with(draft(0, "Maybe not"), json!({"point": "p1"})));
    w.op(json!({"room.reading": {"room": "r", "message": "m2", "offset": 250}}));
    w
}

fn held(w: &mut World) -> Value {
    let reading = w.op(json!({"room.show": {"room": "r"}}))["room"]["reading"].clone();
    let lists = ["messages", "requests", "points", "decisions", "drafts"].map(|l| (l.to_owned(), json!(w.rows(l))));
    json!({"reading": reading, "lists": serde_json::Map::from_iter(lists)})
}

#[test]
fn card_activity_changes_only_the_coordination_and_reopening_brings_the_rest_back() {
    let mut w = busy();
    let before = held(&mut w);
    assert_eq!(before["reading"], json!({"message": "m2", "offset": 250, "following": false, "seq": 2}));
    let drafts = before["lists"]["drafts"].as_array().unwrap();
    assert_eq!(drafts[0]["selection"], json!({"start": 5, "end": 12, "direction": "backward"}));
    assert_eq!(drafts[0]["references"], json!([{"project": "app", "card": "app-1", "finding": 3}]));
    assert_eq!((&drafts[1]["point"], &drafts[1]["text"]), (&json!("p1"), &json!("Maybe not")));
    assert_eq!(before["lists"]["messages"][1]["project"], "site");
    assert_eq!(before["lists"]["messages"][2]["project"], Value::Null);

    let say = json!({"say": {"place": "app-1", "to": "orchestrator", "text": "yes", "kind": "request"}});
    let notice = Command::parse(&say).unwrap();
    w.event(Event::Command { from: Sender::Agent("app-1/builder".into()), cmd: notice });
    for card in ["app-1", "site-1"] {
        let cmd = Command::Close { card: card.into(), why: "dropped".into(), fault: None };
        w.event(Event::Command { from: Sender::Operator, cmd });
    }
    w.reopen();
    assert_eq!(held(&mut w), before);
    let entries = w.rows("entries");
    let lines: Vec<_> = entries.iter().map(|e| (e["project"].as_str().unwrap(), e["line"].as_str().unwrap())).collect();
    assert!(lines.contains(&("app", "message from app-1/builder to orchestrator in app-1")), "{lines:?}");
    assert!(lines.contains(&("app", "app-1 moved from build to closed")), "{lines:?}");
    assert!(lines.contains(&("site", "site-1 moved from build to closed")), "{lines:?}");
    assert_eq!(w.started, ["m1"]);

    let first = entries[0]["id"].as_str().unwrap();
    let reply = json!({"room.reply": {"room": "r", "message": "a2", "text": "yes", "entries": [first]}});
    assert_eq!(w.pa(reply.clone())["list"], "entries");
    assert_eq!(w.pa(reply)["repeated"], true);
    assert_eq!(held(&mut w), before, "a notice's reply stays out of the chat and settles nothing");
    let both =
        json!({"room.reply": {"room": "r", "message": "a3", "text": "Both", "requests": ["m1"], "entries": [first]}});
    assert_eq!(w.pa(both)["list"], "messages");
}

#[test]
fn only_the_operators_decision_settles_a_point_and_it_starts_nothing() {
    let mut w = busy();
    w.op(with(send("m4", "Yes, keep it"), json!({"point": "p1", "draft": 1})));
    w.reopen();
    assert_eq!(w.rows("points")[0]["decision"], Value::Null, "discussing a point leaves it open");
    let requests = w.rows("requests").len();

    let settle =
        json!({"room.decide": {"room": "r", "decision": "d1", "text": "Keep it", "point": "p1", "message": "m4"}});
    assert_eq!(w.ask(&orch("app"), settle.clone()).unwrap_err().code, ErrorCode::Buzz);
    w.ask(&Sender::Operator, with(settle.clone(), json!({"message": "a1"}))).unwrap_err();
    let unnamed = json!({"room.decide": {"room": "r", "decision": "d1", "text": "Keep it", "point": "p1"}});
    w.ask(&Sender::Operator, unnamed).unwrap_err();
    w.op(settle.clone());
    w.reopen();
    assert_eq!(w.op(settle.clone())["repeated"], true);
    w.ask(&Sender::Operator, with(settle.clone(), json!({"text": "Drop it"}))).unwrap_err();
    w.ask(&Sender::Operator, with(settle, json!({"decision": "d2"}))).unwrap_err();

    let decision = &w.rows("decisions")[0];
    assert_eq!((&decision["text"], &decision["message"]), (&json!("Keep it"), &json!("m4")));
    assert_eq!(w.rows("points")[0]["decision"], "d1");
    assert_eq!(w.rows("requests").len(), requests);
    assert_eq!(w.started, ["m1"]);
}

#[test]
fn a_take_carries_what_the_draft_held_and_no_invented_project() {
    let mut w = busy();
    let references = json!([{"project": "app", "card": "app-1", "finding": 3}]);
    let quotes = json!([{"message": "a1", "text": "It builds."}]);
    w.op(with(send("m4", "Look"), json!({"draft": 1, "quotes": quotes, "references": references})));
    w.reopen();
    let taken = w.take("m4").unwrap();
    assert_eq!((&taken["message"]["references"], &taken["message"]["quotes"]), (&references, &quotes));
    assert_eq!(taken["request"]["project"], Value::Null);
    for outside in [json!({"project": "other"}), json!({"references": [{"project": "other", "card": "other-1"}]})] {
        w.ask(&Sender::Operator, with(send("m5", "Look"), outside)).unwrap_err();
    }
    assert_eq!(w.rows("messages").len(), 5);
}

#[test]
fn a_room_reaches_no_seat_no_other_project_and_no_shared_table() {
    let mut w = busy();
    let words = "nobody else reads this";
    w.op(draft(1, words));
    w.op(send("m4", words));
    for from in [Sender::Agent("app-1/builder".into()), orch("other")] {
        for cmd in [json!({"room.show": {"room": "r"}}), send("m9", "hi"), draft(2, "hi")] {
            assert_eq!(w.ask(&from, cmd).unwrap_err().code, ErrorCode::Buzz);
        }
    }
    let shown = w.pa(json!({"room.show": {"room": "r"}}));
    assert!(shown["room"].get("reading").is_none());
    assert_eq!(shown["rows"].as_array().unwrap().len(), 5);
    assert!(w.store.tables_with(words).is_empty());
    assert!(!w.store.tables_with("app-1").is_empty());
}

#[test]
fn a_known_secret_is_masked_in_what_the_pa_writes_and_its_repeat_still_matches() {
    let mut w = busy();
    let text = format!("The key is {SECRET}.");
    let reply = json!({"room.reply": {"room": "r", "message": "a2", "text": text, "requests": ["m1"]}});
    w.pa(reply.clone());
    w.masks = Secrets::default();
    assert_eq!(w.pa(reply)["repeated"], true);
    let point = json!({"room.point": {"room": "r", "point": SECRET, "text": "A point"}});
    w.masks = super::secrets_with(&[("token", SECRET)]);
    w.ask(&orch("app"), point).unwrap_err();
    w.op(send("m4", &text));
    let rows = w.rows("messages");
    let said = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap()["text"].as_str().unwrap().to_owned();
    assert!(!said("a2").contains(SECRET));
    assert_eq!(said("m4"), text);
}

#[test]
fn a_state_of_version_97_gains_rooms_and_keeps_its_live_card() {
    let mut w = World::new();
    w.live_card("app-1", "app");
    let store = std::mem::replace(&mut w.store, Store::in_memory());
    w.store = store.upgraded_from_97();
    w.reopen();
    assert_eq!(w.state.cards["app-1"].stage, Stage::Build);
    w.op(json!({"room.open": {"room": "r", "title": "Planning", "projects": ["app"]}}));
    w.op(send("m1", "Hello"));
    w.reopen();
    assert_eq!(ids(&w.rows("messages")), ["m1"]);
}

#[test]
fn a_page_fits_a_line_and_an_old_place_is_reached() {
    let mut w = World::new();
    let long = "\"".repeat(100 << 10);
    for n in 1..=9 {
        w.op(send(&format!("m{n}"), &long));
    }
    let mut show = |more: Value| w.op(with(json!({"room.show": {"room": "r"}}), more));
    let latest = show(json!({}));
    assert!(latest.to_string().len() < mork_types::protocol::MAX_LINE);
    assert_eq!((ids(latest["rows"].as_array().unwrap()), &latest["earlier"]), (vec!["m8", "m9"], &json!(7)));
    let around = show(json!({"at": 4, "count": 2}));
    assert_eq!(ids(around["rows"].as_array().unwrap()), ["m3", "m4"]);
    assert_eq!((&around["earlier"], &around["later"]), (&json!(2), &json!(5)));
    assert_eq!(ids(show(json!({"after": 4, "count": 1}))["rows"].as_array().unwrap()), ["m5"]);
    assert_eq!(ids(show(json!({"before": 2}))["rows"].as_array().unwrap()), ["m1"]);
    let empty = show(json!({"before": 1}));
    assert_eq!((&empty["earlier"], &empty["later"]), (&json!(0), &json!(9)));
    let huge = w.ask(&Sender::Operator, send("big", &"x".repeat(300 << 10))).unwrap_err();
    assert_eq!(huge.code, ErrorCode::TooLarge);
}
