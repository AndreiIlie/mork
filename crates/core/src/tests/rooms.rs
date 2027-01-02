use super::*;
use mork_types::orchestrator::OrchestratorWhat;
use mork_types::pa_room::{Noted, Room, RoomSource};
use mork_types::protocol::ErrorCode;

const ROOM: &str = "planning";

fn orch(project: &str) -> Sender {
    Sender::Orchestrator(project.into())
}

fn room(e: &mut Engine, id: &str, projects: &[&str]) {
    let projects = projects.iter().map(|p| (*p).into()).collect();
    e.state.rooms.insert(id.into(), Room { id: id.into(), title: "Secret plans".into(), projects });
}

fn world() -> Engine {
    let mut e = Engine::local().with_project("site").with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, BUILDER, Role::Builder, CARD, None);
    e
}

fn commands(room: &str) -> Vec<(&'static str, Command)> {
    let shared = ["room.show", "room.point"];
    let operators = ["room.open", "room.draft", "room.reading", "room.send", "room.decide"];
    let pas = ["room.take", "room.reply", "room.end"];
    let bodies = json!({
        "room.open": {"room": room, "title": "T", "projects": ["app"]},
        "room.show": {"room": room},
        "room.point": {"room": room, "point": "p", "text": "private words"},
        "room.draft": {"room": room, "base": 0, "text": "private words"},
        "room.reading": {"room": room, "message": "m", "offset": 0},
        "room.send": {"room": room, "message": "m", "text": "private words"},
        "room.decide": {"room": room, "decision": "d", "text": "private words"},
        "room.take": {"room": room, "request": "m"},
        "room.reply": {"room": room, "message": "r", "text": "private words", "requests": ["m"]},
        "room.end": {"room": room, "outcome": "completed", "requests": ["m"]},
    });
    let who = [("shared", &shared[..]), ("operator", &operators), ("pa", &pas)];
    let parse = |name: &str| Command::parse(&json!({name: bodies[name]})).unwrap();
    who.iter().flat_map(|(who, names)| names.iter().map(|n| (*who, parse(n)))).collect()
}

fn refusal(e: &mut Engine, from: Sender, cmd: Command) -> (ErrorCode, String) {
    let d = e.send(Event::Command { from, cmd });
    assert!(d.changes.is_empty() && d.intents.is_empty());
    let err = d.answer.unwrap().unwrap_err();
    let row = only(d.journal.iter());
    assert_eq!(row.kind, "buzz");
    let data = row.data.to_string();
    for private in [ROOM, "Secret plans", "private words", "site"] {
        assert!(!data.contains(private), "{data}");
    }
    (err.code, err.message)
}

#[test]
fn no_seat_and_no_outside_orchestrator_reaches_a_room() {
    let mut e = world();
    room(&mut e, ROOM, &["app", "site"]);
    for (who, cmd) in commands(ROOM) {
        assert_eq!(refusal(&mut e, Sender::Agent(BUILDER.into()), cmd.clone()).0, ErrorCode::Buzz);
        let outside = refusal(&mut e, orch("other"), cmd.clone());
        assert_eq!(outside.0, ErrorCode::Buzz);
        let named = |room: &str| commands(room).into_iter().find(|(_, c)| c.name() == cmd.name()).unwrap().1;
        assert_eq!(outside, refusal(&mut e, orch("other"), named("no-such-room")));
        let let_in = |from: Sender| crate::rooms::buzz(&e.state, &from, &cmd).is_none();
        assert_eq!(let_in(Sender::Operator), who != "pa", "{}", cmd.name());
        assert_eq!(let_in(orch("app")), who != "operator", "{}", cmd.name());
        assert_eq!(let_in(orch("site")), who != "operator", "{}", cmd.name());
    }
    refusal(&mut e, Sender::Agent(BUILDER.into()), Command::RoomList {});
    let drafts = Command::parse(&json!({"room.show": {"room": ROOM, "list": "drafts"}})).unwrap();
    assert!(crate::rooms::buzz(&e.state, &Sender::Operator, &drafts).is_none());
    refusal(&mut e, orch("app"), drafts);
}

#[test]
fn an_orchestrator_lists_only_the_rooms_that_cover_its_project() {
    let mut e = world();
    room(&mut e, ROOM, &["app", "site"]);
    room(&mut e, "elsewhere", &["other"]);
    let ids = |from: Sender| -> Vec<String> {
        let rooms = crate::rooms::list(&e.state, &from)["room.list"]["rooms"].as_array().unwrap().clone();
        rooms.iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(ids(Sender::Operator), ["elsewhere", ROOM]);
    assert_eq!(ids(orch("site")), [ROOM]);
    assert_eq!(ids(orch("other")), ["elsewhere"]);
}

fn entries(d: &Decision) -> Vec<(String, String, RoomSource, String)> {
    let event = |c: &Change| {
        let Change::AddRoomEvent(e) = c else { return None };
        let Noted::Event { project, source, line, .. } = &e.data else { panic!("{e:?}") };
        Some((e.room.clone(), project.to_string(), source.clone(), line.clone()))
    };
    d.changes.iter().filter_map(event).collect()
}

fn close(card: &str) -> Event {
    let cmd = Command::Close { card: card.into(), why: "dropped".into(), fault: None };
    Event::Command { from: Sender::Operator, cmd }
}

fn note(to: &str, text: &str) -> Event {
    let cmd = json!({"say": {"place": CARD, "to": to, "text": text, "kind": "request"}});
    Event::Command { from: Sender::Agent(BUILDER.into()), cmd: Command::parse(&cmd).unwrap() }
}

#[test]
fn a_stage_change_adds_one_entry_to_each_covering_room_in_its_own_commit() {
    let mut e = world();
    room(&mut e, ROOM, &["app", "site"]);
    room(&mut e, "second", &["app"]);
    room(&mut e, "elsewhere", &["other"]);
    let stop = Command::Stop { card: Some(CARD.into()), agent: None };
    let paused = e.send(Event::Command { from: Sender::Operator, cmd: stop });
    assert!(e.state.cards[CARD].paused);
    assert!(!entries(&paused).iter().any(|(_, _, s, _)| matches!(s, RoomSource::Card { .. })));

    let d = e.send(close(CARD));
    let stages: Vec<_> = entries(&d).into_iter().filter(|(_, _, s, _)| matches!(s, RoomSource::Card { .. })).collect();
    let moved = |room: &str| {
        let source = RoomSource::Card { card: CARD.into(), finding: None };
        (room.to_owned(), "app".to_owned(), source, "app-1 moved from build to closed".to_owned())
    };
    assert_eq!(stages, [moved(ROOM), moved("second")]);
}

#[test]
fn asks_and_messages_add_entries_without_their_words() {
    let mut e = world();
    room(&mut e, ROOM, &["app"]);
    let d = e.send(note("orchestrator", "yes, go ahead"));
    let (_, project, source, line) = only(entries(&d).into_iter());
    let seq = only(d.changes.iter().filter_map(|c| if let Change::AddMessage(m) = c { Some(m.seq) } else { None }));
    assert_eq!((project.as_str(), source), ("app", RoomSource::Message { place: CARD.into(), seq }));
    assert_eq!(line, "message from app-1/builder to orchestrator in app-1");

    let ask = mork_types::AskId::new("app-1/error/1");
    let raised =
        mork_types::ask::Ask::new(ask.clone(), CARD, Some(CARD.into()), AskKind::Error, Color::Red, "It broke");
    e.state.commit(&[Change::PutAsk(raised)]);
    let asked = |d: &Decision| -> Vec<String> {
        let own =
            |(_, _, s, line): (_, _, RoomSource, String)| (s == RoomSource::Ask { ask: ask.clone() }).then_some(line);
        entries(d).into_iter().filter_map(own).collect()
    };
    let opinion = e.send(Event::Command { from: Sender::Operator, cmd: Command::Opinion { ask: ask.clone() } });
    assert_eq!(asked(&opinion), [format!("ask {ask} sent to orchestrator:app for an opinion")]);
    let given = e.send(Event::Command { from: Sender::Operator, cmd: Command::Give { ask: ask.clone() } });
    assert_eq!(asked(&given), [format!("ask {ask} given to orchestrator:app")]);
    let closed = e.send(close(CARD));
    assert_eq!(asked(&closed), [format!("ask {ask} closed")]);
}

#[test]
fn a_room_changes_nothing_else_a_decision_makes() {
    let bare = |d: Decision| {
        let changes = d.changes.into_iter().filter(|c| !matches!(c, Change::AddRoomEvent(_))).collect::<Vec<_>>();
        (changes, d.intents, d.journal, d.answer)
    };
    let (mut with, mut without) = (world(), world());
    room(&mut with, ROOM, &["app"]);
    room(&mut without, ROOM, &["other"]);
    for event in [note("orchestrator", "yes"), note("orchestrator", "again"), close(CARD)] {
        let (a, b) = (with.send(event.clone()), without.send(event));
        assert!(!entries(&a).is_empty() && entries(&b).is_empty());
        let lines = |d: &Decision| d.changes.iter().filter(|c| matches!(c, Change::AddOrchestratorEvent(_))).count();
        assert_eq!(lines(&a), lines(&b));
        assert_eq!(bare(a), bare(b));
    }
}

#[test]
fn a_routed_asks_opening_is_told_once_and_a_review_line_never() {
    let mut e = world();
    room(&mut e, ROOM, &["app"]);
    let mut ask = mork_types::ask::Ask::new(
        "app-1/answer/1".into(),
        CARD,
        Some(CARD.into()),
        AskKind::Answer,
        Color::Yellow,
        "Which?",
    );
    ask.agent = Some(BUILDER.into());
    let mut d = Decision { changes: vec![Change::PutAsk(ask)], ..Default::default() };
    e.with_ctx(|ctx| {
        crate::messages::streams::record(&e.state, &mut d, ctx);
        crate::messages::delegate::give_opened(&e.state, &mut d, ctx.now);
        crate::rooms::entries::record(&e.state, &mut d, ctx);
    });
    let given =
        |c: &Change| matches!(c, Change::AddOrchestratorEvent(x) if matches!(x.what, OrchestratorWhat::Given(_)));
    assert!(d.changes.iter().any(given));
    assert_eq!(only(entries(&d).into_iter()).3, "ask app-1/answer/1 opened");

    let review = json!({"orchestrator.review": {"section": "notes", "target": "app"}});
    let d = e.send(Event::Command { from: Sender::Operator, cmd: Command::parse(&review).unwrap() });
    assert!(d.answer.unwrap().is_ok() && d.changes.iter().any(|c| matches!(c, Change::AddOrchestratorEvent(_))));
    assert!(!d.changes.iter().any(|c| matches!(c, Change::AddRoomEvent(_))));
}
