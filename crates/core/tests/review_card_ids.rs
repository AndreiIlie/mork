// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{Sim, sha};
use mork_core::decide::{Decision, Event};
use mork_core::post::Poster;
use mork_core::state::unloaded::{Records, companions, wanted};
use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::card::{Card, Mode, Stage};
use mork_types::protocol::ErrorCode;
use mork_types::reply::Role;
use mork_types::review::{Finished, Review, Thread};
use mork_types::state::Sender;
use mork_types::{CardId, Command};
use serde_json::json;

fn review(id: &str, project: &str, pr: u64, now: i64) -> Card {
    let mut card = Card::new(id.into(), project, "Review", Mode::Review, 1, now);
    card.stage = Stage::Review;
    card.pr = Some(pr);
    card.head = Some(sha("head"));
    card.review = Some(Box::new(Review {
        raised: vec![
            serde_json::from_value(json!({
                "n": 1, "round": 1, "by": "reviewer-1", "file": "a.rs", "line": 2, "summary": "Missing guard"
            }))
            .unwrap(),
        ],
        ..Review::default()
    }));
    card
}

#[test]
fn finding_commands_use_the_exact_card_for_permission_and_actions() {
    let mut s = Sim::new();
    let (exact, lower) = ("pr-Ex-7", "pr-ex-7");
    let mut card = review(exact, "Ex", 7, s.now);
    let sibling = review(lower, "ex", 7, s.now);
    s.state.cards.insert(sibling.id.clone(), sibling.clone());

    let what = ActionWhat::Comment {
        source: None,
        card: exact.into(),
        pr: 7,
        file: "a.rs".into(),
        line: 2,
        body: "Missing guard".into(),
        repo: "team/repo".into(),
    };
    let mut p = Poster::for_ctx(&s.state, s.ctx());
    let refused = p.act_as(what, true);
    let mut d = Decision::default();
    p.finish(&mut d);
    s.state.commit(&d.changes);
    s.state.actions.get_mut(&refused).unwrap().status = ActionStatus::Dropped;
    card.review.as_mut().unwrap().raised[0].action = Some(refused);
    s.state.cards.insert(card.id.clone(), card);

    let reword = json!({"reword": {"card": exact, "n": 1, "summary": "Empty input skips the guard"}});
    assert_eq!(
        s.cmd(Sender::Agent(format!("{lower}/foreman").into()), reword.clone()).unwrap_err().code,
        ErrorCode::Buzz
    );
    let answer = s.cmd(Sender::Agent(format!("{exact}/foreman").into()), reword).unwrap();
    assert_eq!(answer["reword"]["card"], exact);
    let action = answer["reword"]["action"].as_str().unwrap();
    assert_eq!(s.state.actions[action].what.card().map(CardId::as_str), Some(exact));

    let finding = &mut s.state.cards.get_mut(exact).unwrap().review.as_mut().unwrap().raised[0];
    finding.comment = Some(101);
    finding.thread = Some(Thread {
        replies: vec![
            serde_json::from_value(json!({"id": 102, "by": "Colleague", "at": "today", "text": "Why?"})).unwrap(),
        ],
        resolved: None,
    });
    let answer = json!({"answer": {"card": exact, "n": 1, "text": "Empty input reaches the parser."}});
    let resolve = json!({"resolve": {"card": exact, "n": 1}});
    let other_reviewer = Sender::Agent(format!("{lower}/reviewer-1").into());
    for (name, command) in [("answer", answer), ("resolve", resolve)] {
        assert_eq!(s.cmd(other_reviewer.clone(), command.clone()).unwrap_err().code, ErrorCode::Buzz);
        assert_eq!(s.operator(command).unwrap()[name]["card"], exact);
    }
    assert!(
        s.pending().iter().any(|a| matches!(&a.what, ActionWhat::ReplyComment { card, .. } if card.as_str() == exact))
    );
    assert!(s.card(exact).review.unwrap().raised[0].resolved);
    assert_eq!(s.card(lower), sibling);
    assert_eq!(s.operator(json!({"resolve": {"card": "PR-EX-7", "n": 1}})).unwrap()["resolve"]["card"], lower);
}

#[test]
fn finding_commands_load_an_archived_exact_match() {
    let (exact, lower) = (CardId::new("pr-Ex-7"), CardId::new("pr-ex-7"));
    for (name, args) in [
        ("reword", json!({"card": exact, "n": 1, "summary": "New words"})),
        ("resolve", json!({"card": exact, "n": 1})),
        ("answer", json!({"card": exact, "n": 1, "text": "New words"})),
        ("findings", json!({"card": exact})),
        ("card.show", json!({"card": exact})),
        ("post", json!({"card": exact})),
    ] {
        let mut s = Sim::new();
        let lower_card = review(&lower, "ex", 7, s.now);
        s.state.cards.insert(lower.clone(), lower_card.clone());
        s.state.unloaded.cards.insert(exact.clone(), Some("Ex".into()));
        let mut archived = review(&exact, "Ex", 7, s.now);
        archived.stage = Stage::Done;
        archived.review.as_mut().unwrap().raised[0].resolved = true;
        let cmd = Command::parse(&json!({(name): args}), false).unwrap();
        let event = Event::Command { from: Sender::Operator, cmd };
        assert_eq!(wanted(&s.state, &event).cards, [exact.clone()].into());
        s.state.absorb(&exact, Records { card: Some(archived), ..Records::default() });
        let result = s.apply(event).answer.unwrap();
        match name {
            "resolve" => assert_eq!(result.unwrap()[name]["already"], true),
            "reword" => assert!(result.unwrap_err().message.contains(exact.as_str())),
            "answer" => assert_eq!(result.unwrap_err().message, "finding #1 is already resolved"),
            _ => assert_eq!(result.unwrap()[name]["card"], exact.as_str()),
        }
        assert_eq!(s.state.cards[&lower], lower_card);
    }
}

#[test]
fn rereview_uses_the_stored_source_and_loads_its_pr_review() {
    let mut s = Sim::new();
    let project = s.config.projects["ex"].clone();
    s.config.projects.insert("Ex".into(), project);
    let (exact, lower, rc, other_rc) = ("Ex-1", "ex-1", "pr-Ex-7", "pr-ex-8");
    let mut subject = Card::new(exact.into(), "Ex", "Our change", Mode::Full, 1, s.now);
    subject.stage = Stage::Done;
    subject.pr = Some(7);
    let mut sibling = Card::new(lower.into(), "ex", "Other change", Mode::Full, 1, s.now);
    sibling.pr = Some(8);
    s.state.cards.insert(lower.into(), sibling);
    s.state.unloaded.cards.insert(exact.into(), Some("Ex".into()));
    s.state.unloaded.cards.insert(rc.into(), Some("Ex".into()));
    s.state.unloaded.cards.insert(other_rc.into(), Some("ex".into()));

    let words = json!({"rereview": {"card": exact, "difficulty": "2.0"}});
    let cmd = Command::parse(&words, false).unwrap();
    let event = Event::Command { from: Sender::Operator, cmd };
    assert_eq!(wanted(&s.state, &event).cards, [CardId::new(exact)].into());
    assert!(companions(&subject).contains(&CardId::new(rc)));
    s.state.absorb(&exact.into(), Records { card: Some(subject), ..Records::default() });
    assert_eq!(wanted(&s.state, &event).cards, [CardId::new(rc)].into());

    let mut failed = review(rc, "Ex", 7, s.now);
    failed.review.as_mut().unwrap().finished =
        Some(Finished { head: sha("head"), on: sha("base"), clean: true, failed: true });
    s.state.absorb(&rc.into(), Records { card: Some(failed), ..Records::default() });
    assert_eq!(
        s.cmd(Sender::Agent(format!("{lower}/builder").into()), words.clone()).unwrap_err().code,
        ErrorCode::Buzz
    );
    let by_builder = s.cmd(Sender::Agent(format!("{exact}/builder").into()), words).unwrap();
    assert_eq!(by_builder["rereview"], json!({"card": exact, "review": rc}));
}

#[test]
fn reads_and_post_find_the_exact_card_before_its_lowercase_sibling() {
    use mork_core::views::journal::Read;
    let mut s = Sim::new();
    let (exact, lower) = ("pr-Ex-7", "pr-ex-7");
    let mut card = review(exact, "web", 7, s.now);
    card.review.as_mut().unwrap().raised[0].summary = "Exact guard".into();
    s.state.cards.insert(card.id.clone(), card);
    s.state.cards.insert(lower.into(), review(lower, "web", 8, s.now));

    for asked in [exact, "PR-EX-7"] {
        let want = if asked == exact { exact } else { lower };
        assert_eq!(s.operator(json!({"findings": {"card": asked}})).unwrap()["findings"]["card"], want);
        assert_eq!(s.operator(json!({"card.show": {"card": asked}})).unwrap()["card.show"]["card"], want);
        assert_eq!(s.operator(json!({"post": {"card": asked}})).unwrap()["post"]["card"], want);
        assert_eq!(Read::new(&s.state, asked, 5, None, None, None, Vec::new()).unwrap().card, want);
    }
    let summary = &s.operator(json!({"findings": {"card": exact}})).unwrap()["findings"]["findings"][0]["summary"];
    assert_eq!(summary, "Exact guard");
}

#[test]
fn qualified_recipients_respect_exact_card_spelling() {
    use mork_core::messages::places::Who;
    use mork_core::messages::routes::{Route, route};
    let mut s = Sim::new();
    let (exact, lower) = ("pr-Ex-7", "pr-ex-7");
    for (card, pr) in [(exact, 7), (lower, 8)] {
        s.state.cards.insert(card.into(), review(card, "web", pr, s.now));
        for (seat, role) in [("foreman", Role::Foreman), ("reviewer-1", Role::Reviewer)] {
            let place = if seat == "foreman" { card.to_owned() } else { format!("{card}/{seat}") };
            let who = Who { key: format!("{card}/{seat}").into(), seat: seat.into(), role, place: place.into() };
            let mut a = mork_core::post::new_agent(&who);
            if seat != "foreman" {
                a.parent = Some(format!("{card}/foreman").into());
            }
            s.state.agents.insert(a.key.clone(), a);
        }
    }
    let foreman = Who {
        key: format!("{exact}/foreman").into(),
        seat: "foreman".into(),
        role: Role::Foreman,
        place: exact.into(),
    };
    let Route::Agent { who, .. } = route(&s.state, &foreman, "pr-Ex-7/reviewer-1", s.ctx()) else {
        panic!("the qualified reviewer isn't placed");
    };
    assert_eq!(who.key.as_str(), "pr-Ex-7/reviewer-1");

    for (from, to) in [(exact, lower), (lower, exact)] {
        let sender = Who { key: format!("{from}/foreman").into(), place: from.into(), ..foreman.clone() };
        let name = format!("{to}/foreman");
        let Route::Agent { who, .. } = route(&s.state, &sender, &name, s.ctx()) else {
            panic!("the sibling foreman isn't placed");
        };
        assert_eq!(who.key.as_str(), name);
        assert!(matches!(route(&s.state, &sender, &format!("{to}/reviewer-1"), s.ctx()), Route::Unplaced { .. }));
    }

    s.state.cards.remove(lower);
    let Route::Agent { who, .. } = route(&s.state, &foreman, "PR-EX-7/reviewer-1", s.ctx()) else {
        panic!("the case-insensitive own reviewer isn't placed");
    };
    assert_eq!(who.key.as_str(), "pr-Ex-7/reviewer-1");
}

#[test]
fn stored_comment_keys_match_by_body_when_the_file_path_holds_an_at_sign() {
    use mork_core::state::unloaded::alike_stored;
    let comment = |body: &str| ActionWhat::Comment {
        source: None,
        card: "pr-ex-7".into(),
        pr: 7,
        file: "packages/@scope/a.rs".into(),
        line: 3,
        body: body.into(),
        repo: "ws/ex".into(),
    };
    let mut s = Sim::new();
    let key = comment("Missing guard").key();
    let stored = &mut s.state.unloaded.actions;
    stored.insert(key.clone(), ("act-3".into(), ActionStatus::Done));
    stored.insert(format!("{key}@act-7"), ("act-7".into(), ActionStatus::Done));
    stored.insert(comment("Another finding").key(), ("act-5".into(), ActionStatus::Done));
    assert_eq!(alike_stored(&s.state, &comment("Missing guard")), ["act-3".into(), "act-7".into()].into());
}

fn branch_review(s: &mut Sim, branch: &str) -> Result<serde_json::Value, mork_types::protocol::ErrorBody> {
    s.operator(json!({"review.branch": {"project": "web", "branch": branch, "difficulty": "3.5"}}))
}

#[test]
fn a_live_branch_review_refuses_another_branch_of_the_same_id() {
    let mut s = Sim::new();
    let id = "branch-web-feature-reader";
    branch_review(&mut s, "feature/reader").unwrap();
    let before = s.card(id);
    let refused = branch_review(&mut s, "feature-reader").unwrap_err();
    assert!(refused.message.contains("is reviewing feature/reader"), "{}", refused.message);
    assert_eq!(s.card(id), before);
}

#[test]
fn an_ended_branch_review_carries_nothing_to_another_branch_of_the_same_id() {
    let mut s = Sim::new();
    let id = CardId::new("branch-web-feature-reader");
    branch_review(&mut s, "feature/reader").unwrap();
    let mut ended = s.card(id.as_str());
    ended.stage = Stage::Done;
    ended.review = review(id.as_str(), "web", 0, s.now).review;
    s.state.cards.insert(id.clone(), ended.clone());

    branch_review(&mut s, "feature-reader").unwrap();
    let other = s.card(id.as_str());
    assert_eq!((other.run, other.branch.as_deref()), (2, Some("feature-reader")));
    assert_eq!(other.review.as_deref(), Some(&Review::default()));

    // The same branch asked again still carries its ended review's findings.
    s.state.cards.insert(id.clone(), ended);
    branch_review(&mut s, "feature/reader").unwrap();
    assert_eq!(s.card(id.as_str()).review.unwrap().raised.len(), 1);
}
