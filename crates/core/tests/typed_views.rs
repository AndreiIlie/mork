// fac-696: an ask's options and pick, and a recap's sketch, travel typed from the hand to the views.

mod common;

use common::{Sim, reply};
use mork_core::views::outside::Outside;
use mork_core::views::screen::screen;
use mork_types::ask::{Ask, AskKind, Choices};
use mork_types::card::Stage;
use mork_types::lease::{Lease, LeaseKind};
use mork_types::state::Sender;
use mork_types::view::SlotState;
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId, LeaseId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";

// why: test helper: a refused start or missing clone job is a test failure.
#[allow(clippy::unwrap_used)]
fn start_at_brief() -> Sim {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
    s
}

// why: test helper: a missing expected ask is a test failure.
#[allow(clippy::unwrap_used)]
fn open_ask(s: &Sim, kind: AskKind) -> Ask {
    s.state.asks.values().find(|a| a.open && a.kind == kind).cloned().unwrap()
}

fn asking(pick: u32) -> Value {
    let mut r = reply("working", "Which one?");
    r["hand"]["message"] = json!("The list shows the total twice.\nRemove the one above?");
    r["hand"]["ask"] = json!(true);
    r["hand"]["options"] = json!(["Yes: keep the one below.", "No: keep both."]);
    r["hand"]["pick"] = json!(pick);
    r["hand"]["reason"] = json!("the one below sits next to its rows.");
    r
}

#[test]
fn an_asks_options_and_pick_are_kept_typed_and_composed_for_readers_of_words() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(1));
    let ask = open_ask(&s, AskKind::Answer);
    let choices = Choices {
        ask: "The list shows the total twice.\nRemove the one above?".into(),
        options: vec!["Yes: keep the one below.".into(), "No: keep both.".into()],
        pick: Some(1),
        reason: "the one below sits next to its rows.".into(),
    };
    assert_eq!(ask.choices.as_ref(), Some(&choices));
    assert_eq!(
        ask.text,
        "The list shows the total twice.\nRemove the one above?\n\n1. Yes: keep the one below.\n2. No: keep both.\n\nI'd pick 1: the one below sits next to its rows."
    );
    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let hand = sc.hands.iter().find(|h| h.ask == ask.id).expect("the ask's hand");
    assert_eq!(hand.choices.as_ref(), Some(&choices));
    assert_eq!(hand.words, ask.text);
    let view = mork_core::views::conversation::messages(&s.state, CARD, Some(0), None);
    let pinned = view.pinned.iter().find(|m| m.open_ask.as_ref() == Some(&ask.id)).expect("pinned question");
    assert_eq!(pinned.seq, hand.seq);
    assert_eq!(hand.message_place.as_str(), CARD);
    assert_eq!(pinned.text, choices.ask);
}

#[test]
fn a_pick_naming_no_option_is_dropped() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(3));
    let choices = open_ask(&s, AskKind::Answer).choices.expect("its choices");
    assert_eq!((choices.pick, choices.reason.as_str()), (None, ""));
}

#[test]
fn an_outlines_typed_sketch_stays_on_the_card_while_the_build_gate_shows_only_deliverables() {
    let mut s = start_at_brief();
    s.state.board.get_mut(CARD).unwrap().description =
        "operator 01.01: Decision: Keep the outline compact.\n\nWords.".into();
    s.cmd(
        Sender::Agent(BUILDER.into()),
        json!({"deliverables": {"card": CARD, "names": [
            "Backend | Add the compact gate | backend=3.5",
            "Web | Render the Build button | ui=2.5",
        ]}}),
    )
    .unwrap();
    let mut recap = common::outline_recap();
    recap["hand"]["message"] = json!("The long outline.");
    recap["hand"]["changes"] = json!(["where: the bills list", "removed: the total above"]);
    recap["hand"]["code_shape"] = json!(["views: drop the upper total"]);
    s.turn(BUILDER, recap);
    let ask = open_ask(&s, AskKind::ApproveBrief);
    let sketch = "What changes\n- where: the bills list\n- removed: the total above\n\nCode shape\n- views: drop the upper total";
    assert_eq!(ask.text, "Approve the outline\n\n1. Backend: Add the compact gate\n2. Web: Render the Build button");
    assert_eq!(s.card(CARD).draft.as_deref(), Some(format!("{sketch}\n\nThe long outline.").as_str()));
    let posted = s
        .messages(CARD)
        .into_iter()
        .find(|m| m.hand.is_some() && m.text.contains("The long outline."))
        .expect("the recap's hand");
    assert_eq!(ask.seq, Some(posted.seq));
    assert_eq!(posted.text, "The long outline.", "the room repeats no sketch: the card keeps it");
    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let hand = sc.hands.iter().find(|h| h.ask == ask.id).expect("the outline gate hand");
    assert!(hand.decisions.is_empty(), "the outline Build gate omits the decisions list");
    assert!(hand.offers.iter().any(|o| o.label == "Build" && matches!(o.command, mork_types::Command::Approve { .. })));
    assert!(room(&s, CARD).offers.iter().any(|o| o.label == "Build"));
    let brief = hand.brief.clone().expect("its sections");
    assert_eq!(
        brief.deliverables,
        [
            mork_types::view::BriefDeliverable { name: "Backend".into(), intent: "Add the compact gate".into() },
            mork_types::view::BriefDeliverable { name: "Web".into(), intent: "Render the Build button".into() },
        ]
    );
    assert!(brief.changes.is_empty() && brief.code_shape.is_empty());
    assert_eq!((brief.deliverable, brief.detail, brief.mock), (None, None, None));
}

// fac-974, fac-983: visual cards keep their mock link on the outline Build gate and written plan approve on deliverables.
#[test]
fn a_visual_card_keeps_its_mock_on_the_build_gate_and_written_plan_approve_on_deliverables() {
    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "visual": true, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    s.state.board.get_mut(CARD).unwrap().description =
        "operator 01.01: Decision: Keep the visual gate.\n\nWords.".into();
    s.outline(CARD);
    s.turn(BUILDER, common::outline_recap());
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(ask.text.starts_with("Approve the outline\n\n1. Implementation: Implement the change\n\nmock:"));
    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let hand = sc.hands.iter().find(|h| h.ask == ask.id).expect("visual outline gate");
    assert!(hand.decisions.is_empty());
    assert!(hand.offers.iter().any(|o| o.label == "Build"));
    let brief = hand.brief.as_ref().expect("visual outline brief");
    assert_eq!(brief.deliverables.len(), 1);
    assert!(brief.mock.is_some() && brief.detail.is_none());

    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let mut plan = reply("brief-ready", "Plan");
    plan["hand"]["changes"] = json!(["Card Room drops Layers."]);
    plan["hand"]["code_shape"] = json!(["CardRoom.tsx drops the band."]);
    plan["hand"]["message"] = json!("Screen layout.");
    s.turn(BUILDER, plan);
    let plan_ask = open_ask(&s, AskKind::ApproveBrief);
    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let hand = sc.hands.iter().find(|h| h.ask == plan_ask.id).expect("visual deliverable approve");
    assert_eq!(hand.decisions, ["Keep the visual gate."]);
    assert!(hand.offers.iter().any(|o| o.label == "approve"));
    let brief = hand.brief.as_ref().expect("visual deliverable brief");
    assert_eq!(brief.changes, ["Card Room drops Layers."]);
    assert_eq!(brief.code_shape, ["CardRoom.tsx drops the band."]);
    assert_eq!(brief.detail.as_deref(), Some("Screen layout."));
    assert!(brief.deliverables.is_empty() && brief.mock.is_some());
    assert_eq!(brief.deliverable.as_deref(), Some("Implementation"));
}

#[test]
fn an_answers_choice_is_kept_and_one_the_ask_lacks_is_refused() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(1));
    let refused =
        s.operator(json!({"say": {"place": CARD, "text": "3", "ask": open_ask(&s, AskKind::Answer).id, "choice": 3}}));
    assert!(refused.is_err(), "option 3 isn't offered: {refused:?}");
    assert!(open_ask(&s, AskKind::Answer).open);
    s.operator(json!({"say": {"place": CARD, "text": "2", "ask": open_ask(&s, AskKind::Answer).id, "choice": 2}}))
        .expect("option 2 is offered");
    let answer = s.messages(CARD).into_iter().rfind(|m| m.text == "2").expect("the answer");
    assert_eq!(answer.choice, Some(2));
    assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::Answer));
}

#[test]
fn an_orchestrators_choice_needs_the_ask_to_be_its_own_projects() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(1));
    let said = json!({"say": {"place": CARD, "text": "1", "ask": open_ask(&s, AskKind::Answer).id, "choice": 1}});
    let refused = s.cmd(Sender::Orchestrator("ex".into()), said.clone());
    assert!(refused.is_err(), "the ask is another project's: {refused:?}");
    assert!(s.messages(CARD).iter().all(|m| m.choice.is_none()), "no choice is kept");
    s.cmd(Sender::Orchestrator("web".into()), said).expect("the card's project's orchestrator answers it");
    assert_eq!(s.messages(CARD).pop().unwrap().choice, Some(1));
}

// fac-982: a routed hand offers the operator nothing, and says so when its project has no orchestrator wake configured.
#[test]
fn a_routed_hand_waits_for_the_orchestrator_and_says_when_no_wake_is_configured() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(1));
    let views = |s: &Sim| {
        let sc = screen(&s.state, &Outside::default(), s.ctx());
        let hand = sc.hands.iter().find(|h| h.kind == AskKind::Answer).expect("the routed hand").clone();
        let board = sc.boards.iter().find(|b| b.project == "web").expect("the project's board");
        (hand, board.unnotified)
    };
    let (hand, board) = views(&s);
    assert!(hand.given && hand.offers.is_empty(), "no ack, give or opinion: {:?}", hand.offers);
    assert!(hand.unnotified && board, "neither wake setting is configured");
    let project = |s: &mut Sim| s.config.projects.get_mut("web").expect("the project").clone();
    for wake in ["waits", "session"] {
        let mut p = project(&mut s);
        (p.orchestrator_waits, p.orchestrator_session) = (wake == "waits", (wake == "session").then(|| "s".into()));
        s.config.projects.insert("web".into(), p);
        let (hand, board) = views(&s);
        assert!(hand.given && !hand.unnotified && !board, "{wake}: a configured wake shows no line");
    }
    let shown = s.operator(json!({"card.show": {"card": CARD}})).expect("card.show");
    assert!(shown["card.show"].get("delegated").is_none() && shown["card.show"].get("self_sustained").is_none());
    let header = room(&s, CARD).card.expect("the card's header");
    assert!(header.about.switches.iter().all(|sw| sw.name != "delegation"));
}

fn room(s: &Sim, id: &str) -> mork_types::view::PlaceView {
    mork_core::views::place::place(&s.state, id, Some(0), &Outside::default(), s.ctx())
}

#[test]
fn only_the_room_summary_normalizes_the_description() {
    let mut s = start_at_brief();
    let mut board = s.state.board[CARD].clone();
    s.state.cards.get_mut(CARD).unwrap().description = "First line.\n  Second line.".into();
    let body = "\r\n  First line.\r\n  Second line.  \r\n";
    board.description = format!("operator 01.01: A note.\r\n{body}");
    s.apply(mork_core::decide::Event::BoardsRead { cards: vec![board], prefixes: Default::default() });
    assert!(s.messages(CARD).iter().any(|m| m.headline.ends_with("card changed") && m.text.contains(body)));
    assert_eq!(room(&s, CARD).summaries[0].text, "First line.\n  Second line.");
}

#[test]
fn room_model_labels_follow_the_model_across_picks_and_picker_options() {
    use mork_types::config::OPUS;

    let mut s = start_at_brief();
    let pick = |model: &str| json!({"pick":{"agent":BUILDER, "model":model}});
    let ambiguous = s.operator(pick("astra")).unwrap_err();
    assert!(ambiguous.message.contains("name one by its id, gpt-6.3-astra or gpt-6.2-astra"), "{}", ambiguous.message);
    s.operator(pick(OPUS)).unwrap();
    s.turn(BUILDER, reply("working", "Ready"));
    s.operator(pick("gpt-6.2-astra")).unwrap();
    let builder = |s: &Sim| room(s, CARD).sessions.into_iter().find(|a| a.agent == BUILDER).unwrap();
    let row = builder(&s);
    assert_eq!(row.label, "Opus 5.5");
    assert_eq!(row.setting.unwrap().model.label, "Opus 5.5");
    assert_eq!(row.pending.unwrap().model.label, "Astra 6.2");
    for (model, label) in [(OPUS, "Opus 5.5"), ("gpt-6.3-astra", "Astra 6.3"), ("gpt-6.2-astra", "Astra 6.2")] {
        assert_eq!(row.choices.iter().find(|c| c.model == model).unwrap().label, label);
    }
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.choice = a.pending.take();
    assert_eq!(builder(&s).label, "Astra 6.2");
    s.operator(pick("gpt-6.3-astra")).unwrap();
    assert_eq!(builder(&s).pending.unwrap().model.label, "Astra 6.3");
}

#[test]
fn gemini_helium_pick_aliases_label_and_effort_limits() {
    let mut s = start_at_brief();
    let builder = |s: &Sim| room(s, CARD).sessions.into_iter().find(|a| a.agent == BUILDER).unwrap();

    s.operator(json!({"pick": {"agent": BUILDER, "model": "helium", "effort": "xhigh"}})).unwrap();
    let row = builder(&s);
    assert_eq!(row.choices.iter().find(|c| c.model == "gemini-helium").unwrap().label, "Helium (Gemini)");
    assert_eq!(row.pending.as_ref().unwrap().model.label, "Helium (Gemini)");
    assert_eq!(s.state.agents[BUILDER].pending.as_ref().unwrap().model, "gemini-helium");

    s.operator(json!({"pick": {"agent": BUILDER, "model": "gemini"}})).unwrap();
    assert_eq!(s.state.agents[BUILDER].pending.as_ref().unwrap().model, "gemini-4-neon");

    s.operator(json!({"pick": {"agent": BUILDER, "model": "gemini-helium", "effort": "low"}})).unwrap();
    assert_eq!(s.state.agents[BUILDER].pending.as_ref().unwrap().model, "gemini-helium");

    let err = s.operator(json!({"pick": {"agent": BUILDER, "model": "gemini-helium", "effort": "max"}})).unwrap_err();
    assert!(err.message.contains("max"), "{}", err.message);
    assert_eq!(mork_types::config::Effort::parse("minimal"), None);
}

#[test]
fn room_controls_parent_and_standing_decisions_follow_the_card() {
    let mut s = start_at_brief();
    s.config.projects.get_mut("web").unwrap().preview = Some("serve".into());
    let card = s.state.cards.get_mut(CARD).unwrap();
    card.preview = true;
    let port = card.port.unwrap();
    s.state.board.get_mut(CARD).unwrap().description =
        "operator 02.01: Decision: Keep both rooms.\noperator 01.01: Decision: Show the preview.\n\nWords.".into();
    let mut child = s.state.agents[BUILDER].clone();
    child.key = "web-1/researcher-1".into();
    child.role = mork_types::reply::Role::Researcher;
    child.place = "web-1/researcher-1/dm".into();
    child.parent = Some(BUILDER.into());
    s.state.agents.insert(child.key.clone(), child);
    let view = room(&s, CARD);
    let row = view.sessions.iter().find(|a| a.agent == "web-1/researcher-1").unwrap();
    assert_eq!(row.parent.as_ref().unwrap().as_str(), BUILDER);
    assert_eq!(view.decisions, ["Show the preview.", "Keep both rooms."]);
    let about = view.card.unwrap().about;
    assert_eq!(about.actions, ["close"]);
    let preview = about.preview.unwrap();
    assert!(preview.on && preview.enabled);
    assert_eq!(preview.url, format!("http://web-1.localhost:{port}/"));
}

#[test]
fn room_sessions_group_children_by_lifecycle_role_then_number() {
    let mut s = start_at_brief();
    let template = s.state.agents[BUILDER].clone();
    use mork_types::reply::Role::{Researcher, Reviewer};
    for (name, role) in [
        ("reviewer-2", Reviewer),
        ("researcher-10", Researcher),
        ("reviewer-10", Reviewer),
        ("researcher-2", Researcher),
    ] {
        let mut child = template.clone();
        child.key = format!("{CARD}/{name}").into();
        child.role = role;
        child.place = format!("{CARD}/{name}/dm").into();
        child.parent = Some(BUILDER.into());
        s.state.agents.insert(child.key.clone(), child);
    }
    let seats: Vec<String> = room(&s, CARD).sessions.into_iter().map(|a| a.agent.as_str().to_owned()).collect();
    let expected = ["builder", "researcher-2", "researcher-10", "reviewer-2", "reviewer-10"];
    assert_eq!(seats, expected.map(|name| format!("{CARD}/{name}")));
}

fn board_with_cards(ids: &[&str]) -> Sim {
    let mut s = Sim::new();
    let mut others = std::collections::BTreeMap::new();
    for id in ids {
        s.board(id, "web");
        others.append(&mut s.state.board);
    }
    s.board(CARD, "web");
    s.state.board.append(&mut others);
    s
}

#[test]
fn first_run_and_restart_offer_only_the_modes_and_defaults_the_engine_applies() {
    use mork_core::decide::Event;
    use mork_core::state::unloaded::{Records, wanted};
    use mork_types::card::{Card, Carried, Mode};
    let mut s = board_with_cards(&["web-2"]);
    let fresh = room(&s, CARD);
    assert!(fresh.card.is_none());
    let start = fresh.start.unwrap();
    assert!(start.modes.full && start.modes.report);

    let id = mork_types::CardId::new(CARD);
    let mut prior = Card::new(id.clone(), "web", "Earlier run", Mode::Full, 1, s.now);
    prior.stage = Stage::Closed;
    prior.carries.push(Carried { id: "web-2".into(), ..Default::default() });
    s.state.cards.insert(id.clone(), prior.clone());
    let start = room(&s, CARD).start.unwrap();
    assert_eq!(start.carries, [mork_types::CardId::new("web-2")]);
    assert!(start.modes.full && start.modes.report);

    s.state.cards.remove(&id);
    prior.head = Some("commit".into());
    prior.visual = true;
    s.state.unloaded.cards.insert(id.clone(), Some(prior.project.clone()));
    let cmd = serde_json::from_value(json!({"watch":{"places":["screen",CARD],"full":true}})).unwrap();
    assert!(wanted(&s.state, &Event::Command { from: Sender::Operator, cmd }).cards.contains(&id));
    s.state.absorb(&id, Records { card: Some(prior), ..Default::default() });
    assert!(room(&s, "web-2").start.is_none());
    let start = room(&s, CARD).start.unwrap();
    assert!(start.visual && start.modes.full && !start.modes.report);
    assert_eq!(start.carries, [mork_types::CardId::new("web-2")]);
}

fn close_run_without_work(s: &mut Sim, carries: &[&str]) -> Result<(), mork_types::protocol::ErrorBody> {
    s.operator(json!({"start": {"card": CARD, "carries": carries, "difficulty": "3.5"}}))?;
    s.operator(json!({"close": {"card": CARD, "why": "Restart separately"}}))?;
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })) {
        s.end_job(&id, json!({"branch": CARD, "bundle": false, "head": null, "clean": true, "dirty": []}));
    }
    s.settle_actions();
    Ok(())
}

#[test]
fn restart_carries_only_available_members_after_a_run_closed_without_work() {
    let mut s = board_with_cards(&["web-2", "web-3", "web-4", "web-5"]);
    close_run_without_work(&mut s, &["web-5", "web-2", "web-4", "web-3"]).unwrap();
    s.operator(json!({"start": {"card": "web-2", "difficulty": "3.5"}})).unwrap();
    s.state.board.get_mut("web-3").unwrap().status = "Done".into();

    let view = room(&s, CARD);
    let start = view.start.unwrap();
    assert!(start.modes.full && start.modes.report);
    assert_eq!(start.carries, [mork_types::CardId::new("web-5"), mork_types::CardId::new("web-4")]);
    assert!(view.offers.iter().all(|o| o.label != "start"));
    s.operator(json!({"start": {"card": CARD, "carries": start.carries, "difficulty": "3.5"}})).unwrap();
    assert_eq!(s.card(CARD).carries.into_iter().map(|k| k.id).collect::<Vec<_>>(), start.carries);
}

#[test]
fn report_restart_is_available_when_a_formerly_carried_card_is_running() {
    let mut s = board_with_cards(&["web-2"]);
    close_run_without_work(&mut s, &["web-2"]).unwrap();
    s.operator(json!({"start": {"card": "web-2", "difficulty": "3.5"}})).unwrap();
    let start = room(&s, CARD).start.unwrap();
    assert!(start.carries.is_empty());
    assert!(start.modes.full && start.modes.report);
    s.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "3.5"}})).unwrap();
    assert!(s.card(CARD).carries.is_empty());
}

// why: the fixture requires a successful post with a sequence number.
#[allow(clippy::expect_used)]
fn post_for_builder(s: &mut Sim, text: &str) -> u64 {
    s.operator(json!({"say": {"place": CARD, "text": text}})).expect("post")["say"]["seq"].as_u64().expect("seq")
}

// why: a missing posted message would make the receipt assertion meaningless.
#[allow(clippy::expect_used)]
fn pending(s: &Sim, seq: u64) -> Option<bool> {
    let page = mork_core::views::conversation::history(&s.state, CARD, u64::MAX, 100, None);
    let pending = page.messages.iter().find(|m| m.seq == seq).expect("posted message").pending;
    let retained = room(s, CARD).unread.into_iter().find(|(n, _)| *n == seq);
    assert_eq!(retained.map(|(_, interruptible)| interruptible), pending, "a row outside the live tail");
    pending
}

#[test]
fn unread_post_interrupts_once_and_continues_with_the_original_messages() {
    use mork_core::decide::{Event, JobEnd};
    use mork_types::protocol::ErrorCode;

    let mut s = start_at_brief();
    let before = post_for_builder(&mut s, "Before turn start.");
    assert_eq!(pending(&s, before), Some(false));
    let job = s.turn_started(BUILDER);
    assert_eq!(pending(&s, before), None);
    let first = post_for_builder(&mut s, "First pending message.");
    let second = post_for_builder(&mut s, "Second pending message.");
    assert_eq!(pending(&s, first), Some(true));
    let cmd = json!({"message.send-now": {"place": CARD, "seq": first}});
    let sibling = Sender::Agent("web-1/researcher-1".into());
    assert_eq!(s.cmd(sibling, cmd.clone()).expect_err("unauthorized").code, ErrorCode::Buzz);
    let count = s.state.messages.len();
    s.operator(cmd.clone()).expect("interrupt");
    assert!(s.state.jobs[&job].interrupted);
    assert!(s.operator(cmd).is_err(), "a stopping turn cannot be cut twice");
    assert_eq!(s.state.messages.len(), count);
    s.apply(Event::JobEnded { id: job, end: JobEnd::Stopped });
    let (_, prompt) = s.turn_started_with_argv(BUILDER, &["x"]);
    assert!(prompt.contains("First pending message.") && prompt.contains("Second pending message."));
    assert_eq!((pending(&s, first), pending(&s, second)), (None, None));
}

#[test]
fn a_delivered_message_stays_unread_until_the_recipient_acknowledges_it() {
    use mork_core::decide::{Event, JobEnd, SessionSeen};

    let mut s = start_at_brief();
    let job = s.turn_started(BUILDER);
    let seq = post_for_builder(&mut s, "Delivered during the turn.");
    s.state.jobs.get_mut(&job).expect("running turn").delivered.push(seq);
    assert_eq!(pending(&s, seq), Some(true));
    s.state.world.live_reads.insert(job.clone(), vec![seq]);
    assert_eq!(pending(&s, seq), None);
    assert!(s.operator(json!({"message.send-now": {"place": CARD, "seq": seq}})).is_err());
    assert!(!s.state.jobs[&job].stop_requested);
    let session = SessionSeen { started: true, taken: vec![seq], ..Default::default() };
    s.apply(Event::JobEnded { id: job, end: JobEnd::Finished { reply: Ok(reply("working", "Read")), session } });
    assert_eq!(pending(&s, seq), None);
}

#[test]
fn an_image_only_say_exposes_pasted_images_in_the_stream_and_history() {
    use std::path::Path;

    let mut s = start_at_brief();
    let images = [
        "/mork/home/pasted/abcd.png",
        "/home/operator/pasted/abcd.png",
        "/mork/home/pasted/sub/abcd.png",
        "/mork/home/pasted/../abcd.png",
        "pasted/abcd.png",
    ];
    s.operator(json!({"say": {"place": CARD, "text": "", "images": images}})).expect("image-only say");
    let root = Path::new("/mork/home/pasted");
    let current = mork_core::views::conversation::messages(&s.state, CARD, None, Some(root));
    let history = mork_core::views::conversation::history(&s.state, CARD, u64::MAX, 20, Some(root));
    let outside = Outside { pasted: Some(root.to_path_buf()), ..Outside::default() };
    let room = mork_core::views::place::place(&s.state, CARD, None, &outside, s.ctx());
    for messages in [&current.messages, &history.messages, &room.messages] {
        let row = messages.iter().find(|m| !m.images.is_empty()).expect("operator image message");
        assert_eq!(row.images[0].url.as_deref(), Some("/images/pasted/abcd.png"));
        assert!(row.images[1..].iter().all(|image| image.url.is_none()));
    }
}

// why: the fixture requires a successful post and a stored message to change.
#[allow(clippy::expect_used)]
#[test]
fn a_messages_stored_intent_shows_in_every_conversation_view_and_is_absent_when_none() {
    let mut s = start_at_brief();
    post_for_builder(&mut s, "plain");
    post_for_builder(&mut s, "noted");
    s.state.messages.last_mut().expect("posted").intent = Some(mork_types::reply::Intent::Update);
    let current = mork_core::views::conversation::messages(&s.state, CARD, None, None);
    let history = mork_core::views::conversation::history(&s.state, CARD, u64::MAX, 100, None);
    for messages in [&current.messages, &history.messages] {
        let noted = messages.iter().find(|m| m.text == "noted").expect("noted");
        let plain = messages.iter().find(|m| m.text == "plain").expect("plain");
        assert_eq!(noted.intent, Some(mork_types::reply::Intent::Update));
        assert_eq!(plain.intent, None);
        assert_eq!(serde_json::to_value(noted).expect("json")["intent"], "update");
        assert!(serde_json::to_value(plain).expect("json").get("intent").is_none());
    }
}

// fac-690: a run carrying cards is one live row, its carried cards riding on it in order.
#[test]
fn a_run_carrying_cards_is_one_live_row_listing_them() {
    let mut s = board_with_cards(&["web-2", "web-3"]);
    s.operator(json!({"start": {"card": CARD, "carries": ["web-2", "web-3"], "difficulty": "3.5"}})).unwrap();
    let boards = screen(&s.state, &Outside::default(), s.ctx()).boards;
    let live = &boards.iter().find(|b| b.project == "web").unwrap().live;
    assert_eq!(live.count, 1);
    assert_eq!(live.cards.len(), 1);
    assert_eq!(live.cards[0].id, CARD);
    let carried: Vec<(&str, &str)> = live.cards[0].carried.iter().map(|k| (k.id.as_str(), k.title.as_str())).collect();
    assert_eq!(carried, [("web-2", "The title of web-2"), ("web-3", "The title of web-3")]);
}

// why: test helper: a missing board or live row is a test failure.
#[allow(clippy::unwrap_used)]
fn slot_of(s: &Sim, outside: &Outside) -> Option<SlotState> {
    let boards = screen(&s.state, outside, s.ctx()).boards;
    let live = &boards.iter().find(|b| b.project == "web").unwrap().live;
    live.cards.iter().find(|r| r.id == CARD).and_then(|r| r.live.as_ref()).unwrap().slot
}

fn lease(holder: &str) -> Lease {
    Lease {
        id: LeaseId::new(format!("{holder}-{CARD}")),
        project: "web".into(),
        card: Some(CardId::new(CARD)),
        holder: AgentKey::new(holder),
        kind: LeaseKind::Checks,
        reclaim_by: None,
    }
}

// fac-936: a live row shows waiting for a parked slot wait or agent, running for an engine lease, nothing for a builder's own.
#[test]
fn a_live_rows_slot_mark_follows_parked_waits_and_engine_leases() {
    let mut s = start_at_brief();
    let mut outside = Outside::default();
    assert_eq!(slot_of(&s, &outside), None);

    let purpose = Purpose::Check { card: CardId::new(CARD), head: common::sha("head"), fork: common::sha("fork") };
    s.state.cards.get_mut(CARD).expect("the card").gates.slot_wait = Some(purpose);
    assert_eq!(slot_of(&s, &outside), Some(SlotState::Waiting));
    s.state.cards.get_mut(CARD).expect("the card").paused = true;
    assert_eq!(slot_of(&s, &outside), None, "a paused card's runs don't start, so it isn't waiting");
    s.state.cards.get_mut(CARD).expect("the card").paused = false;
    s.state.cards.get_mut(CARD).expect("the card").gates.slot_wait = None;

    outside.slot_waits.insert(AgentKey::new(BUILDER));
    assert_eq!(slot_of(&s, &outside), Some(SlotState::Waiting), "an agent parked in mork test");
    outside.slot_waits.clear();

    for (key, place) in [("web-1/builder/dm", "web-1/builder/dm"), ("web-1/researcher-1", "web-1/researcher-1/dm")] {
        let mut agent = s.state.agents[BUILDER].clone();
        agent.key = key.into();
        agent.place = place.into();
        s.state.agents.insert(agent.key.clone(), agent);
        outside.slot_waits.insert(AgentKey::new(key));
        assert_eq!(slot_of(&s, &outside), Some(SlotState::Waiting), "parked {key}");
        outside.slot_waits.clear();
    }

    let own = lease(BUILDER);
    s.state.leases.insert(own.id.clone(), own);
    assert_eq!(slot_of(&s, &outside), None, "a builder's own lease is not the engine's run");

    let engine = lease("engine");
    s.state.leases.insert(engine.id.clone(), engine);
    outside.slot_waits.insert(AgentKey::new(BUILDER));
    assert_eq!(slot_of(&s, &outside), Some(SlotState::Running), "running wins over a parked agent");
}

#[test]
fn replacing_a_question_refuses_late_words_and_choices_without_effects() {
    for from in [Sender::Operator, Sender::Orchestrator("web".into())] {
        for number in [None, Some(1)] {
            let mut s = start_at_brief();
            s.turn(BUILDER, asking(1));
            let old = open_ask(&s, AskKind::Answer);
            s.cmd(from.clone(), json!({"say": {"place": CARD, "text": "Check again"}})).unwrap();
            assert!(s.state.asks[&old.id].open);
            s.turn(BUILDER, asking(1));
            let current = open_ask(&s, AskKind::Answer);
            assert_ne!(old.id, current.id);
            assert_eq!(old.choices, current.choices);
            assert!(s.state.asks[&old.id].answered_ms.is_none());
            let mut say = json!({"say": {"place": CARD, "text": "Yes", "ask": old.id}});
            if let Some(n) = number {
                say["say"]["choice"] = json!(n);
            }
            let cmd = mork_types::Command::parse(&say, false).unwrap();
            let d = s.apply(mork_core::decide::Event::Command { from: from.clone(), cmd });
            assert_eq!(d.answer.unwrap().unwrap_err().code, mork_types::protocol::ErrorCode::Refused);
            assert!(d.changes.is_empty() && d.intents.is_empty() && d.journal.is_empty());
            assert!(s.state.asks[&current.id].open);
            say["say"]["ask"] = json!(current.id);
            s.cmd(from.clone(), say).unwrap();
            assert!(!s.state.asks[&current.id].open);
            assert!(s.state.asks[&current.id].answered_ms.is_some());
            let last = s.messages(CARD).pop().unwrap();
            assert_eq!(last.choice, number);
            assert_eq!(last.delegated.as_ref(), from.is_orchestrator().then_some(&current.id));
        }
    }
}

#[test]
fn an_answer_needs_the_right_seat_and_a_choice_needs_an_ask() {
    let mut s = start_at_brief();
    s.turn(BUILDER, asking(1));
    let ask = open_ask(&s, AskKind::Answer).id;
    assert!(s.operator(json!({"say": {"place": CARD, "text": "1", "choice": 1}})).is_err());
    assert!(s.operator(json!({"say": {"place": "web-1/builder/dm", "text": "Yes", "ask": ask}})).is_err());
    assert!(s.state.asks[&ask].open);
}

#[test]
fn claude_56_alias_ambiguity_labels_and_benchmarks() {
    use mork_core::views::timeline::{Mark, points};
    use mork_types::config::{Cli, Effort, bench};

    let mut s = start_at_brief();
    let builder = |s: &Sim| room(s, CARD).sessions.into_iter().find(|a| a.agent == BUILDER).unwrap();
    for (alias, expected) in
        [("opus", "claude-opus-5-6 or claude-opus-5-5"), ("sonnet", "claude-sonnet-5-6 or claude-sonnet-5-5")]
    {
        for cli in [None, Some("claude")] {
            let mut pick = json!({"agent": BUILDER, "model": alias});
            if let Some(c) = cli {
                pick["cli"] = json!(c);
            }
            let err = s.operator(json!({"pick": pick})).unwrap_err();
            let tail = format!("name one by its id, {expected}");
            assert!(err.message.contains(&tail), "{alias} ({cli:?}): {}", err.message);
            for id in expected.split(" or ") {
                assert_eq!(err.message.matches(id).count(), 1, "{alias}: {}", err.message);
            }
        }
        let expected_id = if alias == "opus" { "claude-opus-5-5" } else { "claude-sonnet-5-5" };
        s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": alias, "effort": "high"}})).unwrap();
        let pending = &s.state.agents[BUILDER].pending.as_ref().unwrap();
        assert_eq!((pending.cli, pending.model.as_str(), pending.effort), (Cli::Agy, expected_id, Effort::High));
    }

    let row = builder(&s);
    for (cli, model, label) in [
        (Cli::Claude, "claude-opus-5-6", "Opus 5.6"),
        (Cli::Claude, "claude-sonnet-5-6", "Sonnet 5.6"),
        (Cli::Claude, "claude-opus-5-5", "Opus 5.5"),
        (Cli::Claude, "claude-sonnet-5-5", "Sonnet 5.5"),
        (Cli::Agy, "claude-opus-5-5", "Opus 5.5"),
        (Cli::Agy, "claude-sonnet-5-5", "Sonnet 5.5"),
    ] {
        assert_eq!(row.choices.iter().find(|c| c.cli == cli && c.model == model).unwrap().label, label);
    }
    assert!(!row.choices.iter().any(|c| c.cli == Cli::Agy && c.model.ends_with("-5-6")));

    for (model, effort, label) in [
        ("claude-sonnet-5-6", Effort::Xhigh, "Sonnet 5.6"),
        ("claude-opus-5-6", Effort::Max, "Opus 5.6"),
        ("claude-sonnet-5-5", Effort::High, "Sonnet 5.5"),
        ("claude-opus-5-5", Effort::High, "Opus 5.5"),
    ] {
        s.operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": model, "effort": effort.as_str()}}))
            .unwrap();
        assert_eq!(builder(&s).pending.unwrap().model.label, label);
        let row = json!({"deliverable": "d", "model": model, "effort": effort.as_str()});
        let (pts, _) = points(&[(1, "deliverable.completed", &row)]);
        assert!(matches!(&pts[0].mark, Mark::Rolled { pick: Some(p), .. } if p.label == label), "{:?}", pts[0].mark);
    }

    for (model, expected) in [
        ("claude-opus-5-6", [60.30, 60.33, 62.82, 63.60, 66.61]),
        ("claude-sonnet-5-6", [46.23, 49.48, 55.03, 58.30, 59.92]),
        ("claude-opus-5-5", [30.30, 42.69, 45.89, 52.35, 54.06]),
        ("claude-sonnet-5-5", [20.05, 24.11, 34.28, 43.72, 49.91]),
    ] {
        let got: Vec<f64> = Effort::ALL.into_iter().map(|e| bench::benchmark(model, e).unwrap()).collect();
        assert_eq!(got, expected, "{model}");
    }
}
