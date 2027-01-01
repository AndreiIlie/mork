use super::*;
use mork_types::lookback::Read;

fn report(e: &mut Engine, card: &str) {
    e.container(card, "foreman", Some(BASE));
    e.send(Event::LookbackPrepared { card: card.into(), from: None, inputs: "lookback.json".into() });
    let job = e.job(&format!("{card}/foreman"), JobKind::Turn, None);
    let id = job.id.clone();
    e.send(Event::TurnPrepared { job, session: None });
    e.send(Event::JobRunning { id: id.clone() });
    let reply = json!({
        "schema":SCHEMA_VERSION, "outcome":"report-ready", "messages":[], "findings":[], "risks":[], "unread":[],
        "hand":{"color":"green", "headline":"Read", "message":"", "ask":false},
    });
    e.finish(id, reply, vec![]);
}

#[test]
fn both_look_backs_start_by_command_and_record_their_end() {
    for (read, name) in [(Read::Pulse, "pulse"), (Read::DeepSweep, "deep-sweep")] {
        let mut e = Engine::local().with_scores();
        let started = e.operator(Command::Lookback { project: "app".into(), read: Some(name.into()) });
        assert_eq!(started, json!({"lookback":{"card":"lookback-app-1"}}));
        e.fetch(BASE);
        report(&mut e, "lookback-app-1");
        assert!(e.state.lookbacks.is_empty());
        e.operator(Command::Done { card: "lookback-app-1".into() });
        assert_eq!(e.state.cards["lookback-app-1"].stage, Stage::Done);
        assert_eq!(e.state.lookbacks["app"].keys().collect::<Vec<_>>(), [&read]);
    }
}

#[test]
fn a_scheduled_pulse_starts_on_its_notes_and_ends_by_itself() {
    let mut e = Engine::local().with_scores();
    let pass = serde_json::from_value(json!({"mode":"scheduled", "notes":2})).unwrap();
    e.config.projects.get_mut("app").unwrap().passes.insert(Read::Pulse, pass);
    e.send(Event::Tick);
    for n in 1..=2 {
        assert!(e.state.cards.is_empty(), "before lesson {n}");
        let add = json!({"notes.add":{"kind":"lesson", "text":format!("Lesson {n}."), "project":"app"}});
        e.operator(serde_json::from_value(add).unwrap());
        e.send(Event::Tick);
    }
    let run = e.state.cards["lookback-app-1"].lookback.clone().unwrap();
    assert_eq!(run.read, Read::Pulse);
    e.fetch(BASE);
    report(&mut e, "lookback-app-1");
    assert_eq!(e.state.cards["lookback-app-1"].stage, Stage::Done);
    assert!(e.state.lookbacks["app"].contains_key(&Read::Pulse));
}
