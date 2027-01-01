use super::*;
use mork_types::config::{Cli, PoolConfig};
use mork_types::usage::{Held, Stance};

fn at_front() -> Engine {
    let mut e = Engine::local();
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, None);
    e.expect_move(CARD, BASE, HEAD);
    e
}

fn start_move(e: &mut Engine) -> ActionId {
    e.start_action(|w| matches!(w, ActionWhat::MoveBase { .. }))
}

fn pending_move(e: &Engine) -> ActionId {
    only(e.pending().filter(|a| matches!(a.what, ActionWhat::MoveBase { .. }))).id.clone()
}

#[test]
fn cards_join_the_back_in_verification_order_and_only_the_front_lands() {
    let mut e = at_front();
    let first = start_move(&mut e);
    e.verify("app-2", "second", BASE);
    e.verify("app-3", "third", BASE);
    e.review("app-3", "third", None);
    e.review("app-2", "second", None);
    for (card, ahead) in [(CARD, 0), ("app-3", 1), ("app-2", 2)] {
        let status = e.operator(Command::Merge { card: card.into() });
        assert_eq!(status["merge"]["ahead"], ahead);
    }
    assert!(e.landings().is_empty());
    e.done(first, json!({}));
    assert_eq!(only(e.records("card.landed"))["head"], HEAD);
    e.expect_move("app-3", BASE, "third");
}

#[test]
fn a_moved_base_requires_the_builder_to_join_and_verify_again_before_landing() {
    let mut e = Engine::local().with_suite();
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, None);
    e.suite(CARD, HEAD, HEAD, IMAGE, 0);
    let id = start_move(&mut e);
    e.done(id, json!({"base_moved":true, "base_tip":"new-base"}));
    assert!(e.records("card.landed").next().is_none());
    e.import("new-base");
    assert!(only(e.requests()).contains("new-base"));
    e.verify(CARD, "joined", "new-base");
    e.review(CARD, "joined", None);
    assert!(e.landings().is_empty());
    e.suite(CARD, "joined", "joined", IMAGE, 0);
    e.expect_move(CARD, "new-base", "joined");
}

#[test]
fn a_base_conflict_leaves_verification_and_goes_to_the_builder() {
    let mut e = Engine::local();
    e.submit(CARD, HEAD, BASE);
    e.check(CARD, HEAD, 0);
    e.fetch("new-base");
    assert!(matches!(e.work(CARD), Purpose::Candidate { on, .. } if on == "new-base"));
    e.answer(CARD, json!({"conflicts":["clash.rs"]}));
    e.import("new-base");
    assert!(only(e.requests()).contains("clash.rs"));
    assert_eq!(e.room().card.unwrap().stage, Stage::Build);
    assert!(e.landings().is_empty());
    e.verify("app-2", "clear", "new-base");
    e.review("app-2", "clear", None);
    e.expect_move("app-2", "new-base", "clear");
}

fn cannot_start(e: &mut Engine, id: &ActionId) {
    let attempt = e.send(Event::ActionStarted { id: id.clone(), prepared: None });
    assert!(!attempt.journal.iter().any(|j| j.kind == "action.started"));
    assert!(e.landings().is_empty());
}

#[test]
fn stop_defers_the_same_pending_landing_until_resume() {
    let mut e = at_front();
    let id = pending_move(&e);
    e.operator(Command::Stop { card: Some(CARD.into()), agent: None });
    cannot_start(&mut e, &id);
    e.resume(CARD);
    assert_eq!(start_move(&mut e), id);
    e.done(id, json!({}));
    assert_eq!(only(e.records("card.landed"))["head"], HEAD);
}

fn restart(e: &mut Engine) {
    let board = serde_json::from_value(json!({
        "id":CARD, "project":"app", "title":"Feature", "description":"", "acceptance":[],
        "file":"feature.md", "status":"In Progress", "done_status":"Done"
    }))
    .unwrap();
    e.send(Event::BoardsRead { cards: vec![board], prefixes: Default::default() });
    // Starting another run requires one available builder, even though no turn will run.
    let m = crate::agents::models::choices().find(|m| m.cli == Cli::Codex).unwrap();
    let pool = m.cli.as_str().to_owned();
    e.config.pools.insert(pool.clone(), PoolConfig { monthly: Some(1), ..Default::default() });
    e.state.commit(&[Change::PutStance(Held { pool, stance: Stance::Burn, until_ms: None })]);
    e.scores = Scores::parse(
        &json!({
            "demand":{"default":[1,1,1,1,1]}, "fixed":{"pulse":1, "deep-sweep":1, "dream":1, "pr-review":1},
            "scores":[{"seat":"builder.reasoning", "cli":m.cli, "model":m.model, "effort":m.cli.efforts(&m.model)[0],
                       "elo":1, "price":1}]
        })
        .to_string(),
    )
    .unwrap();
    e.operator(Command::Start {
        card: CARD.into(),
        mode: None,
        difficulty: "2.0".into(),
        visual: None,
        carries: vec![],
        fixes: None,
    });
}

#[test]
fn closing_drops_a_pending_landing_even_when_the_card_starts_again() {
    let mut e = at_front();
    let id = pending_move(&e);
    e.operator(Command::Close { card: CARD.into(), why: "superseded".into(), fault: None });
    cannot_start(&mut e, &id);
    let remove = e.start_action(|w| matches!(w, ActionWhat::RemoveClone {card,..} if card == CARD));
    e.done(remove, json!({}));
    restart(&mut e);
    e.resume(CARD);
    cannot_start(&mut e, &id);
    assert!(e.records("card.landed").next().is_none());
}

fn withdraw(e: &mut Engine) {
    e.operator(Command::Brief { card: CARD.into(), words: None });
    assert_eq!(e.room().card.unwrap().stage, Stage::Brief);
}

fn withdraw_during_publication(opening: bool) -> Engine {
    let mut e = Engine::hosted(MergeMode::Approval);
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, None);
    let mut id = e.start_action(|w| matches!(w, ActionWhat::Push { .. }));
    if opening {
        e.done(id, json!({}));
        id = e.start_action(|w| matches!(w, ActionWhat::OpenPr { .. }));
    }
    withdraw(&mut e);
    e.done(id, if opening { json!({"pr":7}) } else { json!({}) });
    e
}

#[test]
fn back_to_brief_discards_pending_results_but_keeps_successful_pushes_and_openings() {
    let mut e = Engine::local();
    e.submit(CARD, HEAD, BASE);
    let check = e.start_job(CARD);
    withdraw(&mut e);
    e.finish(check, checks(HEAD, IMAGE, 0), vec![]);
    assert!(e.records("merge.queued").next().is_none() && e.records("checks.result").next().is_none());

    let mut e = Engine::local().with_suite();
    e.verify(CARD, HEAD, BASE);
    let suite = e.start_job(CARD);
    e.review(CARD, HEAD, Some(ISSUE));
    withdraw(&mut e);
    e.finish(suite, run(HEAD, HEAD, IMAGE, 0, false), vec![]);
    assert!(!only(e.requests()).contains(ISSUE));
    assert!(e.landings().is_empty() && e.records("suite.result").next().is_none());
    assert!(!e.state.owed_work.values().any(crate::queue::joins::is_import));

    let mut e = at_front();
    let id = pending_move(&e);
    withdraw(&mut e);
    cannot_start(&mut e, &id);

    for opening in [false, true] {
        let e = withdraw_during_publication(opening);
        assert_eq!(e.state.cards[CARD].pushed.as_deref(), Some(HEAD));
        assert_eq!(e.room().card.unwrap().about.pr, opening.then_some(7));
        assert!(e.landings().is_empty());
        assert!(!e.state.asks.values().any(|a| a.open && a.kind == AskKind::ApprovePr));
    }
}

#[test]
fn a_repeated_landing_result_lands_the_card_only_once() {
    let mut e = at_front();
    let id = start_move(&mut e);
    e.done(id.clone(), json!({}));
    e.done(id, json!({}));
    assert_eq!(only(e.records("card.landed"))["head"], HEAD);
    assert!(!e.state.asks.values().any(|a| a.open));
    assert!(e.landings().is_empty());
}
