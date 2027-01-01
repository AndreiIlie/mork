use super::*;
use crate::decide::Intent;
use mork_types::state::Retiring;

const OTHER: &str = "app-2";

fn closing(e: &mut Engine, card: &str, stage: Stage) -> Sender {
    let key = format!("{card}/builder");
    put_card(e, card, "app", Mode::Full, stage);
    put_agent(e, &key, Role::Builder, card, None);
    let mut a = e.state.agents[key.as_str()].clone();
    a.retiring = Some(Retiring { remove: false, asked: true, resumed: false });
    e.state.commit(&[Change::PutAgent(a)]);
    Sender::Agent(key.as_str().into())
}

// A seat whose card has ended, so that its edits apply at once.
fn seated() -> (Engine, Sender) {
    let mut e = Engine::local();
    let seat = closing(&mut e, CARD, Stage::Done);
    (e, seat)
}

fn lines(d: &Decision) -> Vec<(&str, &str)> {
    d.intents
        .iter()
        .filter_map(|i| match i {
            Intent::Wake { project, text } => Some((project.as_str(), text.as_str())),
            _ => None,
        })
        .collect()
}

#[track_caller]
fn edit(e: &mut Engine, from: &Sender, cmd: Command) -> Decision {
    let d = e.send(Event::Command { from: from.clone(), cmd });
    assert!(matches!(d.answer, Some(Ok(_))), "{:?}", d.answer);
    d
}

#[track_caller]
fn write_in(e: &mut Engine, memory: &str, from: &Sender, name: &str) -> Decision {
    let (description, text) = ("One line".into(), "Contents".into());
    edit(e, from, Command::MemoryWrite { memory: memory.into(), name: name.into(), description, text, new: Some(true) })
}

#[track_caller]
fn write(e: &mut Engine, from: &Sender, name: &str) -> Decision {
    write_in(e, "app", from, name)
}

fn nine() -> (Engine, Sender) {
    let (mut e, seat) = seated();
    for n in 1..=9 {
        assert!(lines(&write(&mut e, &seat, &format!("file-{n}"))).is_empty());
    }
    (e, seat)
}

const LINE: [(&str, &str); 1] = [("app", "10 new memories in app")];

#[test]
fn every_tenth_new_file_gives_one_wake_line() {
    let (mut e, seat) = nine();
    assert_eq!(lines(&write(&mut e, &seat, "file-10")), LINE);
    for n in 11..=19 {
        assert!(lines(&write(&mut e, &seat, &format!("file-{n}"))).is_empty());
    }
    assert_eq!(lines(&write(&mut e, &seat, "file-20")), LINE);
}

#[test]
fn only_a_file_a_seat_creates_counts_toward_the_wake_line() {
    let orchestrator = Sender::Orchestrator("app".into());
    let (mut e, seat) = seated();
    write(&mut e, &orchestrator, "from-before");
    for n in 1..=9 {
        write(&mut e, &seat, &format!("file-{n}"));
    }
    for (from, name) in
        [(&seat, "file-1"), (&seat, "from-before"), (&orchestrator, "file-2"), (&orchestrator, "its-own")]
    {
        assert!(lines(&write(&mut e, from, name)).is_empty(), "{name}");
    }
    assert!(lines(&write(&mut e, &Sender::Operator, "his-own")).is_empty());
    assert!(lines(&write_in(&mut e, "general", &Sender::Operator, "general-one")).is_empty());
    assert_eq!(lines(&write(&mut e, &seat, "file-10")), LINE);
}

#[test]
fn a_new_file_deleted_before_the_wake_line_does_not_count() {
    for by_seat in [true, false] {
        let (mut e, seat) = nine();
        let from = if by_seat { seat.clone() } else { Sender::Orchestrator("app".into()) };
        edit(&mut e, &from, Command::MemoryDelete { memory: "app".into(), name: "file-3".into() });
        assert!(lines(&write(&mut e, &seat, "file-10")).is_empty());
        assert_eq!(lines(&write(&mut e, &seat, "file-11")), LINE);
    }
}

#[test]
fn a_held_new_file_counts_once_its_card_ends() {
    let (mut e, _) = nine();
    let held = closing(&mut e, OTHER, Stage::Build);
    for name in ["held-1", "held-2"] {
        assert!(lines(&write(&mut e, &held, name)).is_empty());
    }
    assert_eq!(e.state.cards[OTHER].staged_memory.len(), 2);
    assert_eq!(e.state.memory_tallies["app"].new_files.len(), 9);

    let d = edit(&mut e, &Sender::Operator, Command::Close { card: OTHER.into(), why: "dropped".into(), fault: None });
    assert_eq!(lines(&d), LINE);
    assert_eq!(e.state.memory_tallies["app"].new_files, ["held-2"]);
}
