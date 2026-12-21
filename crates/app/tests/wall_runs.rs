// fac-480: the engine's exception to the wall is bounded by the requesting seat and literal test words.
#![cfg(feature = "faults")]
// why: assertions in a wall-boundary test may fail with the input that broke the boundary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mork_core::decide::{Ctx, Decision};
use mork_core::messages::places::Who;
use mork_core::state::State;
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::Config;
use mork_types::reply::Role;
use mork_types::state::Sender;

fn request(config: &Config, project: &str, mode: Mode, role: Role, words: &[&str]) -> Decision {
    request_at(config, Stage::Brief, (project, mode, role), words)
}

fn request_at(config: &Config, stage: Stage, (project, mode, role): (&str, Mode, Role), words: &[&str]) -> Decision {
    let mut state = State::default();
    let mut card = Card::new("fac-1".into(), project, "Wall test permissions", mode, 1, 0);
    card.stage = stage;
    state.cards.insert(card.id.clone(), card);
    let room = matches!(role, Role::Foreman | Role::Builder);
    let name = if room { role.as_str().into() } else { format!("{}-1", role.as_str()) };
    let key = format!("fac-1/{name}");
    let place = if room { "fac-1".into() } else { format!("{key}/dm") };
    let agent =
        mork_core::post::new_agent(&Who { key: key.into(), seat: role.as_str().into(), role, place: place.into() });
    let from = Sender::Agent(agent.key.clone());
    state.agents.insert(agent.key.clone(), agent);
    let command: Vec<String> = words.iter().map(|w| (*w).into()).collect();
    mork_core::queue::leases::lease(
        &state,
        &from,
        "walls",
        &command,
        Ctx {
            reservation_costs: None,
            scores: &Default::default(),
            now: 1,
            config,
            unavailable_ports: &Default::default(),
            faults: true,
            skip_stall_nudges: false,
            claude_accounts: &Default::default(),
            vibe_status: &mork_types::usage::VibePoolStatus::default(),
        },
    )
}

#[test]
fn fac480_wall_test_requests_respect_the_wall_boundary() {
    let mut config = mork_engine::config::parse(
        "[mork]\nproject = \"mork\"\n[git]\nauthor = \"A <a@example.invalid>\"\n\
         [projects.mork]\nrepo = \"/repo\"\nboard = { kind = \"markdown\", path = \"/board\" }\ntest = \"true\"\n\
         [projects.other]\nrepo = \"/other\"\nboard = { kind = \"markdown\", path = \"/other-board\" }\ntest = \"true\"\n",
    )
    .unwrap();
    config.mork.max_test_runs = 0;
    for (project, mode, role) in [
        ("other", Mode::Full, Role::Builder),
        ("mork", Mode::Full, Role::Foreman),
        ("mork", Mode::Review, Role::Foreman),
        ("mork", Mode::Review, Role::Reviewer),
        ("mork", Mode::Full, Role::Researcher),
        ("mork", Mode::Report, Role::Foreman),
        ("mork", Mode::Full, Role::Echo),
    ] {
        let d = request(&config, project, mode, role, &["t1_walls"]);
        assert!(matches!(d.answer, Some(Err(_))), "{project} {mode:?} {role:?}: {d:?}");
        assert!(d.changes.is_empty() && d.intents.is_empty(), "{d:?}");
    }
    let invalid: &[&[&str]] = &[
        &[],
        &["--no-default-features"],
        &["../t1_walls"],
        &["/t1_walls"],
        &["--all-targets"],
        &["t1_*"],
        &["t1_walls.rs"],
        &[""],
        &["t1 walls"],
        &["t1_walls", "--all-targets"],
        &["t1_walls", "one two"],
        &["t1_walls", ""],
        &["t1_walls", "one", "two"],
        &["--no-default-features", "t1_walls", "--features=faults"],
    ];
    for words in invalid {
        let d = request(&config, "mork", Mode::Full, Role::Builder, words);
        assert!(matches!(d.answer, Some(Err(_))), "{words:?}: {d:?}");
        assert!(d.changes.is_empty() && d.intents.is_empty(), "{d:?}");
    }
    config.mork.max_test_runs = 1;
    for words in [&["t1_walls"][..], &["--no-default-features", "t1_walls", "production"][..]] {
        let d = request(&config, "mork", Mode::Full, Role::Builder, words);
        assert!(matches!(d.answer, Some(Ok(ref v)) if v["lease"]["walls"] == true), "{d:?}");
    }
}

// fac-863: the card's builder runs wall tests at brief, or from a writable turn, never beside a build's writer.
#[test]
fn fac863_a_builder_at_build_needs_a_writable_turn_for_wall_tests() {
    let mut config = mork_engine::config::parse(
        "[mork]\nproject = \"mork\"\n[git]\nauthor = \"A <a@example.invalid>\"\n\
         [projects.mork]\nrepo = \"/repo\"\nboard = { kind = \"markdown\", path = \"/board\" }\ntest = \"true\"\n",
    )
    .unwrap();
    config.mork.max_test_runs = 1;
    let d = request_at(&config, Stage::Build, ("mork", Mode::Full, Role::Builder), &["t1_walls"]);
    assert!(matches!(d.answer, Some(Err(ref e)) if e.message.contains("writable turn")), "{d:?}");
    let d = request_at(&config, Stage::Brief, ("mork", Mode::Full, Role::Builder), &["t1_walls"]);
    assert!(matches!(d.answer, Some(Ok(ref v)) if v["lease"]["walls"] == true), "{d:?}");
}
