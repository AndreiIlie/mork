// fac-664: ending a card stops running start and train jobs once, blocks revival, and still releases train clones.

mod common;

use common::{Sim, sha};
use mork_core::decide::{Event, Intent, JobEnd, SessionSeen};
use mork_core::state::unloaded::{Records, wanted};
use mork_types::action::ActionWhat;
use mork_types::card::{Card, Mode, Stage};
use mork_types::state::Sender;
use mork_types::work::Purpose;
use mork_types::{CardId, Command};
use serde_json::{Value, json};

// why: a missing card in the start response is a test failure.
#[allow(clippy::unwrap_used)]
fn begin_lookback(s: &mut Sim, project: &str) -> String {
    s.operator(json!({"lookback": {"project": project}})).unwrap()["lookback"]["card"].as_str().unwrap().to_owned()
}

fn assert_stayed_done(s: &mut Sim, id: &str) {
    assert_eq!(s.stage(id), Stage::Done);
    assert!(s.card(id).failed_job.is_none());
    assert_eq!(s.card(id).job_cuts, 0);
    assert!(s.open_jobs(|p| p.card().is_some_and(|c| c.as_str() == id)).is_empty());
    assert!(s.state.owed_work.values().all(|w| w.card().is_none_or(|c| c.as_str() != id)));
    assert!(s.pending().is_empty());
    assert!(!s.owed(&format!("{id}/foreman")));
    assert!(s.state.asks.values().all(|a| !a.open));
}

fn card_command(verb: &str, id: &str) -> Value {
    let mut args = json!({"card": id});
    if verb == "close" {
        args["why"] = json!("Review ended.");
    }
    json!({(verb): args})
}

#[test]
fn stop_close_and_done_use_the_stored_case_of_review_ids() {
    for (ending, stage) in [("close", Stage::Closed), ("done", Stage::Done)] {
        let mut s = Sim::new();
        let project = s.config.projects["ex"].clone();
        s.config.projects.insert("Ex".into(), project);
        let pr = serde_json::from_value(json!({
            "pr": 7, "author": "colleague", "title": "Fix", "branch": "fix", "head": sha("fix"), "ours": false
        }))
        .unwrap();
        s.apply(Event::OpenPrsRead { project: "Ex".into(), prs: vec![pr] });
        s.operator(json!({"review": {"project": "Ex", "pr": 7, "difficulty": "2.0"}})).unwrap();
        s.operator(json!({"review.branch": {"project": "Ex", "branch": "feature", "difficulty": "2.0"}})).unwrap();
        for id in ["pr-Ex-7", "branch-Ex-feature"] {
            assert_eq!(s.operator(card_command("stop", id)).unwrap()["stop"]["card"], id);
            assert!(s.card(id).paused);
            assert_eq!(s.operator(card_command("resume", id)).unwrap()["resume"]["card"], id);
            assert!(!s.card(id).paused);
            assert_eq!(s.operator(card_command(ending, id)).unwrap()[ending]["card"], id);
            assert_eq!(s.stage(id), stage);
        }
    }
}

#[test]
fn stop_close_and_done_fall_back_to_lowercase_report_ids() {
    for (ending, stage) in [("close", Stage::Closed), ("done", Stage::Done)] {
        let mut s = Sim::new();
        s.board("web-10", "web");
        s.operator(json!({"start": {"card": "web-10", "mode": "report", "difficulty": "2.0"}})).unwrap();
        assert_eq!(s.operator(card_command("stop", "WEB-10")).unwrap()["stop"]["card"], "web-10");
        assert!(s.card("web-10").paused);
        assert_eq!(s.operator(card_command("resume", "WEB-10")).unwrap()["resume"]["card"], "web-10");
        assert!(!s.card("web-10").paused);
        assert_eq!(s.operator(card_command(ending, "WEB-10")).unwrap()[ending]["card"], "web-10");
        assert_eq!(s.stage("web-10"), stage);
        if ending == "close" {
            assert!(
                s.journal.iter().any(|(_, kind, card, _)| kind == "card.closed" && card.as_deref() == Some("web-10"))
            );
        }
    }
}

#[test]
fn stop_close_and_done_load_an_archived_exact_match_before_using_the_lowercase_id() {
    let exact = CardId::new("branch-Web-feature");
    let lower = CardId::new("branch-web-feature");
    for verb in ["stop", "resume", "close", "done"] {
        let mut s = Sim::new();
        let mut archived = Card::new(exact.clone(), "Web", "Feature", Mode::Review, 1, s.now);
        archived.stage = Stage::Done;
        let live = Card::new(lower.clone(), "web", "Feature", Mode::Review, 1, s.now);
        s.state.cards.insert(lower.clone(), live.clone());
        s.state.unloaded.cards.insert(exact.clone(), Some("Web".into()));

        let cmd = Command::parse(&card_command(verb, exact.as_str()), false).unwrap();
        let event = Event::Command { from: Sender::Operator, cmd };
        let loads = wanted(&s.state, &event);
        assert_eq!(loads.cards, [exact.clone()].into());
        for id in loads.cards {
            s.state.absorb(&id, Records { card: Some(archived.clone()), ..Records::default() });
        }
        let error = s.apply(event).answer.unwrap().unwrap_err();
        assert!(error.message.contains(exact.as_str()), "{}", error.message);
        assert_eq!(s.state.cards[&lower], live);
    }
}

#[test]
fn done_stops_lookback_clone_and_blocks_revival_with_or_without_stop() {
    let mut s = Sim::new();
    s.config.projects.get_mut("web").unwrap().install = Some("true".into());
    for unstopped in [false, true] {
        let lb = begin_lookback(&mut s, "web");
        s.settle_actions();
        let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == lb))[0].clone();
        s.intents.clear();
        s.operator(json!({"done": {"card": lb}})).unwrap();
        assert_eq!(s.intents.iter().filter(|i| **i == Intent::StopJob { id: clone.clone() }).count(), 1);
        assert!(s.state.jobs[&clone].stop_requested);
        s.settle_actions();
        if unstopped {
            s.state.jobs.get_mut(&clone).unwrap().stop_requested = false;
        }
        s.end_job(&clone, json!({"lookback": {}}));
        assert_stayed_done(&mut s, &lb);
    }
    let next = begin_lookback(&mut s, "web");
    assert_eq!(s.stage(&next), Stage::Starting);
}

#[test]
fn done_blocks_report_revival_and_retries_on_clone_or_install_end() {
    let mut s = Sim::new();
    s.config.projects.get_mut("web").unwrap().install = Some("true".into());
    let cases = [
        (false, true, JobEnd::Finished { reply: Ok(json!({})), session: SessionSeen::default() }),
        (true, false, JobEnd::Finished { reply: Ok(json!({})), session: SessionSeen::default() }),
        (true, true, JobEnd::Finished { reply: Ok(json!({})), session: SessionSeen::default() }),
        (true, true, JobEnd::Cut { session: SessionSeen::default() }),
        (true, true, JobEnd::Failed { words: "boom".into() }),
    ];
    for (i, (on_install, unstopped, end)) in cases.into_iter().enumerate() {
        let id = format!("web-{}", i + 10);
        s.board(&id, "web");
        s.operator(json!({"start": {"card": id, "mode": "report", "difficulty": "3.5"}})).unwrap();
        s.settle_actions();
        let mut job = s.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == id))[0].clone();
        if on_install {
            s.end_job(&job, json!({}));
            job = s.open_jobs(|p| matches!(p, Purpose::Install { card, .. } if card.as_str() == id))[0].clone();
        }
        s.intents.clear();
        s.operator(json!({"done": {"card": id}})).unwrap();
        assert_eq!(s.intents.iter().filter(|i| **i == Intent::StopJob { id: job.clone() }).count(), 1);
        assert!(s.state.jobs[&job].stop_requested);
        s.settle_actions();
        if unstopped {
            s.state.jobs.get_mut(&job).unwrap().stop_requested = false;
        }
        s.apply(Event::JobEnded { id: job, end });
        assert_stayed_done(&mut s, &id);
    }
}

#[test]
fn ending_card_with_running_train_job_stops_once_and_releases_train_clone() {
    let mut s = Sim::new();
    let rc = s
        .operator(
            json!({"review.branch": {"project": "web", "branch": "feat", "difficulty": "3.5"}}),
        )
        .unwrap()["review.branch"]["card"]
        .as_str()
        .unwrap()
        .to_owned();
    let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project.as_str() == "web"));
    s.returned(&fetch.id, Ok(json!({"base_tip": sha("base1"), "tips": {"feat": sha("h1")}})));
    let cand = s.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone();
    let Purpose::Candidate { clone, .. } = s.purpose(&cand) else { panic!("expected candidate job") };
    s.intents.clear();
    s.operator(json!({"done": {"card": rc}})).unwrap();
    assert_eq!(s.intents.iter().filter(|i| **i == Intent::StopJob { id: cand.clone() }).count(), 1);
    assert!(!s.has_action(|w| matches!(w, ActionWhat::RemoveTrain { card, .. } if card.as_str() == rc)));
    s.settle_actions();
    s.end_job(&cand, json!({}));
    assert!(
        s.has_action(|w| matches!(w, ActionWhat::RemoveTrain { card, clone: c } if card.as_str() == rc && *c == clone))
    );
    assert_eq!(s.stage(&rc), Stage::Done);
    assert!(s.card(&rc).failed_job.is_none());

    s.through_brief("web-1", "web");
    s.built("web-1", "h1", "base1");
    s.checks("web-1", 0, &[]);
    let full_cand =
        s.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == "web-1"))[0].clone();
    let Purpose::Candidate { clone: full_clone, .. } = s.purpose(&full_cand) else {
        panic!("expected candidate job");
    };
    s.intents.clear();
    s.operator(json!({"close": {"card": "web-1", "why": "dropped"}})).unwrap();
    assert_eq!(s.intents.iter().filter(|i| **i == Intent::StopJob { id: full_cand.clone() }).count(), 1);
    assert!(!s.has_action(|w| matches!(w, ActionWhat::RemoveTrain { card, .. } if card.as_str() == "web-1")));
    s.end_job(&full_cand, json!({}));
    assert!(s.has_action(
        |w| matches!(w, ActionWhat::RemoveTrain { card, clone: c } if card.as_str() == "web-1" && *c == full_clone)
    ));
    assert_eq!(s.stage("web-1"), Stage::Closed);
}

// fac-986: a snapshot's fill is no card's job, so however it ends it moves no card, owes no work and asks nothing.
#[test]
fn a_snapshot_fill_ending_changes_no_card() {
    let mut s = Sim::new();
    s.board("web-30", "web");
    s.operator(json!({"start": {"card": "web-30", "mode": "report", "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let ends = [
        JobEnd::Finished { reply: Ok(json!({"published": true})), session: SessionSeen::default() },
        JobEnd::Finished { reply: Ok(json!({"published": false})), session: SessionSeen::default() },
        JobEnd::Failed { words: "boom".into() },
        JobEnd::Cut { session: SessionSeen::default() },
        JobEnd::Stopped,
    ];
    for end in ends {
        let fill = Purpose::Snapshot { project: "web".into(), key: "k".into() };
        s.intents.push(Intent::StartJob { purpose: fill });
        let job = s.open_jobs(|p| matches!(p, Purpose::Snapshot { .. }))[0].clone();
        let (cards, owed, asks) = (s.state.cards.clone(), s.state.owed_work.clone(), s.state.asks.clone());
        s.intents.clear();
        s.apply(Event::JobEnded { id: job.clone(), end });
        assert!(s.state.jobs[&job].settled.is_some());
        assert_eq!(s.intents, []);
        assert!(s.state.cards == cards && s.state.owed_work == owed && s.state.asks == asks);
    }
}
