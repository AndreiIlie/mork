// fac-964: a card's whiteboards. `board.write` and `board.delete` change the board of the row the card is in, among
// agents only for the card's own seat, and post nothing; `card.show` and the room's view read them back.

// why: a refused setup command or a missing job fails the fixture.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::decide::Event;
use mork_core::state::Change;
use mork_core::views::outside::Outside;
use mork_types::Command;
use mork_types::card::Stage;
use mork_types::protocol::ErrorBody;
use mork_types::state::Sender;
use mork_types::whiteboard::{Layer, Node, Whiteboard};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";

// The card at brief, in Spec, its builder seated.
fn start(s: &mut Sim) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn as_builder(s: &mut Sim, cmd: Value) -> Result<Value, ErrorBody> {
    s.cmd(Sender::Agent(BUILDER.into()), cmd)
}

// The builder writes a bare node, and the answer says which board took it.
fn write(s: &mut Sim, layer: &str, node: &str) -> Value {
    let answer = as_builder(s, json!({"board.write": {"card": CARD, "layer": layer, "node": node}})).unwrap();
    answer["board.write"]["board"].clone()
}

fn cut(s: &mut Sim, names: &[&str]) {
    let names: Vec<_> = names.iter().map(|name| format!("{name} | Implement {name}")).collect();
    as_builder(s, json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
}

fn approve_plan(s: &mut Sim) {
    let mut recap = reply("brief-ready", "Plan");
    recap["hand"]["message"] = json!("Build the approved deliverable.");
    s.turn(BUILDER, recap);
    assert_eq!(s.stage(CARD), Stage::Build);
}

// The outline's approve: the card stays at brief, its first deliverable planned in a row of its own.
fn approve_outline(s: &mut Sim) {
    s.outline_approved(CARD);
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn node(name: &str) -> Node {
    Node { name: name.into(), ..Node::default() }
}

fn board(layers: &[(&str, &[&str])]) -> Whiteboard {
    let layer = |(name, nodes): &(&str, &[&str])| Layer {
        name: (*name).to_owned(),
        nodes: nodes.iter().map(|n| node(n)).collect(),
    };
    Whiteboard { layers: layers.iter().map(layer).collect() }
}

fn show(s: &mut Sim) -> Value {
    s.operator(json!({"card.show": {"card": CARD}})).unwrap()["card.show"].clone()
}

#[test]
fn a_write_puts_a_new_layer_and_node_last_and_replaces_a_node_whole_in_place() {
    let mut s = Sim::new();
    start(&mut s);
    let band = json!({"card": CARD, "layer": " UI ", "node": " Band ", "text": "A band above the chat.",
        "links": "Data\n Button ", "url": "https://example.com/mock"});
    let answer = as_builder(&mut s, json!({"board.write": band})).unwrap();
    assert_eq!(answer, json!({"board.write": {"card": CARD, "board": "card", "layer": "UI", "node": "Band"}}));
    let written = Node {
        name: "Band".into(),
        text: "A band above the chat.".into(),
        links: vec!["Data".into(), "Button".into()],
        url: Some("https://example.com/mock".into()),
    };
    assert_eq!(s.card(CARD).whiteboard.layers, [Layer { name: "UI".into(), nodes: vec![written] }]);

    write(&mut s, "Service", "Data");
    write(&mut s, "UI", "Button");
    for links in [json!("[\"Data\", \"Later\"]"), json!(["Data", "Later"])] {
        s.operator(json!({"board.write": {"card": CARD, "layer": "UI", "node": "Band", "links": links}})).unwrap();
        let rewritten = Node { links: vec!["Data".into(), "Later".into()], ..node("Band") };
        let ui = Layer { name: "UI".into(), nodes: vec![rewritten, node("Button")] };
        assert_eq!(s.card(CARD).whiteboard.layers, [ui, Layer { name: "Service".into(), nodes: vec![node("Data")] }]);
    }
}

#[test]
fn a_delete_removes_one_node_or_a_layer_with_its_nodes() {
    let mut s = Sim::new();
    start(&mut s);
    for (layer, name) in [("UI", "Band"), ("UI", "Button"), ("Service", "Data")] {
        write(&mut s, layer, name);
    }
    let gone = as_builder(&mut s, json!({"board.delete": {"card": CARD, "layer": "UI", "node": "Band"}})).unwrap();
    assert_eq!(gone, json!({"board.delete": {"card": CARD, "board": "card", "layer": "UI", "node": "Band"}}));
    assert_eq!(s.card(CARD).whiteboard, board(&[("UI", &["Button"]), ("Service", &["Data"])]));
    let gone = s.cmd(Sender::Orchestrator("web".into()), json!({"board.delete": {"card": CARD, "layer": "UI"}}));
    assert_eq!(gone.unwrap(), json!({"board.delete": {"card": CARD, "board": "card", "layer": "UI"}}));
    assert_eq!(s.card(CARD).whiteboard, board(&[("Service", &["Data"])]));
}

#[test]
fn a_write_or_a_delete_is_refused_with_its_reason_and_changes_nothing() {
    let mut s = Sim::new();
    start(&mut s);
    write(&mut s, "UI", "Band");
    let drawn = s.card(CARD).whiteboard;
    let write_of = |layer: &str, node: &str| json!({"board.write": {"card": CARD, "layer": layer, "node": node}});
    let mut linked = write_of("UI", "Mock");
    linked["board.write"]["url"] = json!("javascript:alert(1)");
    let node_gone = json!({"board.delete": {"card": CARD, "layer": "UI", "node": "Other"}});
    let own = Sender::Agent(BUILDER.into());
    let child = Sender::Agent("web-1/researcher-1".into());
    let cases = [
        (Sender::Agent("web-2/builder".into()), write_of("UI", "Other"), "the card's own `builder`"),
        (child.clone(), write_of("UI", "Other"), "the card's own `builder`"),
        (child, json!({"board.delete": {"card": CARD, "layer": "UI"}}), "the card's own `builder`"),
        (own.clone(), write_of("Service", "Band"), "the layer \"UI\" already holds a node \"Band\""),
        (own.clone(), linked, "starts with http:// or https://"),
        (own.clone(), write_of("  ", "Other"), "neither empty"),
        (own.clone(), write_of("UI", " "), "neither empty"),
        (own.clone(), json!({"board.delete": {"card": CARD, "layer": "Service"}}), "no layer \"Service\""),
        (own.clone(), node_gone.clone(), "no node \"Other\""),
        (own, json!({"board.write": {"card": "web-9", "layer": "UI", "node": "Other"}}), "no card `web-9`"),
    ];
    for (from, cmd, why) in cases {
        let refused = s.cmd(from, cmd.clone()).unwrap_err();
        assert!(refused.message.contains(why), "{cmd}: {}", refused.message);
        assert_eq!(s.card(CARD).whiteboard, drawn, "{cmd}");
    }

    s.operator(json!({"close": {"card": CARD, "why": "Not wanted"}})).unwrap();
    for cmd in [write_of("UI", "Other"), node_gone] {
        let refused = s.operator(cmd).unwrap_err();
        assert!(refused.message.contains("is closed: its board no longer changes"), "{}", refused.message);
    }
    assert_eq!(s.card(CARD).whiteboard, drawn);
}

#[test]
fn a_cut_cards_write_lands_on_the_card_in_spec_and_on_the_current_deliverable_from_the_outlines_approve() {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine", "Window"]);
    assert_eq!(write(&mut s, "Service", "Spec"), "card");
    approve_outline(&mut s);
    assert_eq!(write(&mut s, "Service", "First"), 1);
    approve_plan(&mut s);
    assert_eq!(write(&mut s, "Service", "First"), 1);
    let mut built = reply("built", "Engine done");
    (built["review"], built["next_difficulty"]) = (Value::Null, json!("reasoning=3.8"));
    built["handoff"] = json!("src/engine.rs parses the input.");
    s.turn(BUILDER, built);
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
    assert_eq!((s.stage(CARD), s.card(CARD).plan.unwrap().current), (Stage::Brief, 1));
    assert_eq!(write(&mut s, "Service", "Second"), 2);

    let boards =
        [board(&[("Service", &["Spec"])]), board(&[("Service", &["First"])]), board(&[("Service", &["Second"])])];
    let c = s.card(CARD);
    let plan = c.plan.unwrap();
    assert_eq!([&c.whiteboard, &plan.deliverables[0].whiteboard, &plan.deliverables[1].whiteboard], boards.each_ref());

    let shown = show(&mut s);
    let layers = |b: &Whiteboard| json!(b.layers);
    assert_eq!(shown["board"], layers(&boards[0]));
    assert_eq!(shown["deliverables"][0]["board"], layers(&boards[1]));
    assert_eq!(shown["deliverables"][1]["board"], layers(&boards[2]));
    let room = mork_core::views::place::place(&s.state, CARD, Some(0), &Outside::default(), s.ctx());
    let rows = room.plan.unwrap().deliverables;
    assert_eq!([&room.whiteboard, &rows[0].deliverable.whiteboard, &rows[1].deliverable.whiteboard], boards.each_ref());

    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    let back = s.card(CARD);
    assert_eq!((back.stage, back.plan, &back.whiteboard), (Stage::Brief, None, &boards[0]));
    assert_eq!(write(&mut s, "Service", "Again"), "card");
}

#[test]
fn a_card_of_one_deliverable_and_a_report_card_keep_the_cards_board_alone() {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine"]);
    assert_eq!(write(&mut s, "Service", "Spec"), "card");
    approve_outline(&mut s);
    assert_eq!(write(&mut s, "Service", "Spec"), "card");
    approve_plan(&mut s);
    assert_eq!(write(&mut s, "Service", "Build"), "card");
    let drawn = board(&[("Service", &["Spec", "Build"])]);
    let c = s.card(CARD);
    assert_eq!((&c.whiteboard, c.plan.unwrap().deliverables[0].whiteboard.is_empty()), (&drawn, true));
    let shown = show(&mut s);
    assert_eq!((&shown["board"], &shown["deliverables"][0]["board"]), (&json!(drawn.layers), &json!(drawn.layers)));
    let room = mork_core::views::place::place(&s.state, CARD, Some(0), &Outside::default(), s.ctx());
    assert_eq!((&room.whiteboard, &room.plan.unwrap().deliverables[0].deliverable.whiteboard), (&drawn, &drawn));

    s.board("web-2", "web");
    s.operator(json!({"start": {"card": "web-2", "mode": "report", "difficulty": "2.0"}})).unwrap();
    s.settle_actions();
    s.operator(json!({"deliverables": {"card": "web-2", "names": ["Read", "Show"]}})).unwrap();
    let subsystem = json!({"board.write": {"card": "web-2", "layer": "Service", "node": "Reader"}});
    let answer = s.cmd(Sender::Agent("web-2/foreman".into()), subsystem.clone()).unwrap();
    assert_eq!(answer["board.write"]["board"], "card");
    assert_eq!(s.card("web-2").whiteboard, board(&[("Service", &["Reader"])]));
    let refused = s.cmd(Sender::Agent(BUILDER.into()), subsystem).unwrap_err();
    assert!(refused.message.contains("the card's own `foreman`"), "{}", refused.message);
}

#[test]
fn a_write_and_a_delete_post_nothing_wake_nobody_and_journal_nothing() {
    let mut s = Sim::new();
    start(&mut s);
    let said = s.messages(CARD).len();
    let owed = s.state.agents[BUILDER].owed.clone();
    for cmd in [
        json!({"board.write": {"card": CARD, "layer": "UI", "node": "Band"}}),
        json!({"board.delete": {"card": CARD, "layer": "UI", "node": "Band"}}),
    ] {
        let cmd = Command::parse(&cmd, false).unwrap();
        let d = s.apply(Event::Command { from: Sender::Operator, cmd });
        assert!(matches!(d.changes.as_slice(), [Change::PutCard(_)]), "{:?}", d.changes);
        assert!(d.intents.is_empty() && d.journal.is_empty(), "{:?} {:?}", d.intents, d.journal);
    }
    assert_eq!(s.messages(CARD).len(), said);
    assert_eq!(s.state.agents[BUILDER].owed, owed);
}

// A plan drawn as a board of two layers: a node with text and an arrow, and a node that opens a mock.
fn draw_plan(s: &mut Sim) -> &'static str {
    let service =
        json!({"card": CARD, "layer": "Service", "node": "totals", "text": " Sums a month. ", "links": ["Bills page"]});
    as_builder(s, json!({"board.write": service})).unwrap();
    let ui = json!({"card": CARD, "layer": "UI", "node": "Bills page", "url": "http://web-1.localhost:1/"});
    as_builder(s, json!({"board.write": ui})).unwrap();
    "### UI\n\n#### Bills page\n\nOpens: http://web-1.localhost:1/\n\n### Service\n\n#### totals\n\nSums a month.\n\nArrows to: Bills page"
}

fn plan_recap() -> Value {
    let mut recap = reply("brief-ready", "Plan");
    recap["hand"]["message"] = json!("The plan is drawn.");
    recap
}

fn plan_ask(s: &Sim) -> Option<mork_types::ask::Ask> {
    s.state.asks.values().find(|a| a.open && a.kind == mork_types::ask::AskKind::ApproveBrief).cloned()
}

// Why the builder's recap was refused, its card left without a draft; nothing where it wasn't.
fn refused(s: &mut Sim, recap: Value) -> String {
    s.turn(BUILDER, recap);
    assert!(s.card(CARD).draft.is_none() && plan_ask(s).is_none());
    let owed = s.state.agents[BUILDER].owed.clone();
    let Some(mork_types::state::Owed::Correction { reason, .. }) = owed else { return String::new() };
    reason
}

// fac-964, fac-974: a deliverable's plan is its board. On a non-visual card `brief-ready` records that board text
// under the outline's approval and moves straight to Build; on a visual card it waits for the operator's approve.
#[test]
fn a_plans_recap_takes_its_text_from_its_board_and_the_approve_keeps_it() {
    let mut s = Sim::new();
    start(&mut s);
    approve_outline(&mut s);
    let text = draw_plan(&mut s);
    s.turn(BUILDER, plan_recap());
    let c = s.card(CARD);
    assert!(c.draft.is_none() && c.sketch.is_none() && plan_ask(&s).is_none());
    let approved = c.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).expect("self-approved plan");
    assert_eq!((c.stage, approved.text.as_str()), (Stage::Build, text));
    assert!(s.owed(BUILDER), "non-visual deliverable moves straight to build");
    let row = s.journal.iter().find(|(_, k, _, _)| k == "brief.approved").expect("the approval's row");
    assert_eq!(row.3["brief"], text);

    let mut sv = Sim::new();
    sv.config.mork.vite = Some("vite".into());
    sv.board(CARD, "web");
    sv.operator(json!({"start": {"card": CARD, "visual": true, "difficulty": "3.5"}})).unwrap();
    sv.settle_actions();
    let id = sv.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    sv.end_job(&id, json!({}));
    sv.settle_actions();
    approve_outline(&mut sv);
    let text = draw_plan(&mut sv);
    sv.turn(BUILDER, plan_recap());
    let c = sv.card(CARD);
    assert_eq!((c.draft.as_deref(), c.sketch.as_ref()), (Some(text), None));
    let ask = plan_ask(&sv).expect("the visual plan's ask");
    assert!(ask.text.starts_with("Approve Implementation"), "{}", ask.text);
    let posted = sv.messages(CARD).into_iter().find(|m| Some(m.seq) == ask.seq).expect("the recap's hand");
    assert_eq!(posted.text, "The plan is drawn.", "the room shows the note, not the plan");
    let sc = mork_core::views::screen::screen(&sv.state, &Outside::default(), sv.ctx());
    let brief = sc.hands.iter().find(|h| h.ask == ask.id).and_then(|h| h.brief.clone()).expect("its sections");
    assert!(brief.board && brief.changes.is_empty() && brief.code_shape.is_empty());
    assert_eq!(brief.detail.as_deref(), Some(text));
    sv.operator(json!({"approve": {"card": CARD}})).unwrap();
    let c = sv.card(CARD);
    let approved = c.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).expect("its approval");
    assert_eq!((c.stage, approved.text.as_str()), (Stage::Build, text));
    let row = sv.journal.iter().find(|(_, k, _, _)| k == "brief.approved").expect("the approval's row");
    assert_eq!(row.3["brief"], text);
}

#[test]
fn a_plans_recap_is_refused_without_a_drawn_board_and_with_a_sketch() {
    let mut s = Sim::new();
    start(&mut s);
    approve_outline(&mut s);
    assert!(refused(&mut s, plan_recap()).contains("draw the plan with `board.write`"));

    let mut s = Sim::new();
    start(&mut s);
    approve_outline(&mut s);
    draw_plan(&mut s);
    let mut sketched = plan_recap();
    sketched["hand"]["changes"] = json!(["where: the bills list"]);
    assert!(refused(&mut s, sketched).contains("leave `changes` and `code_shape` empty"));
}

// A write under a waiting plan withdraws its recap, so no approve takes a board other than the one offered; the
// outline is a text, and a write in Spec leaves its recap waiting.
#[test]
fn a_write_withdraws_a_waiting_plan_and_leaves_a_waiting_outline() {
    let mut s = Sim::new();
    start(&mut s);
    s.outline(CARD);
    s.turn(BUILDER, common::outline_recap());
    let answer = as_builder(&mut s, json!({"board.write": {"card": CARD, "layer": "UI", "node": "Band"}})).unwrap();
    assert!(answer["board.write"].get("withdrawn").is_none() && s.card(CARD).draft.is_some());
    assert!(plan_ask(&s).is_some(), "the outline still waits");

    for delete in [false, true] {
        let mut s = Sim::new();
        s.config.mork.vite = Some("vite".into());
        s.board(CARD, "web");
        s.operator(json!({"start": {"card": CARD, "visual": true, "difficulty": "3.5"}})).unwrap();
        s.settle_actions();
        let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
        s.end_job(&id, json!({}));
        s.settle_actions();
        approve_outline(&mut s);
        draw_plan(&mut s);
        s.turn(BUILDER, plan_recap());
        assert!(s.card(CARD).draft.is_some() && plan_ask(&s).is_some());
        let said = s.messages(CARD).len();
        let node = json!({"card": CARD, "layer": "UI", "node": "Bills page"});
        let cmd = if delete { json!({"board.delete": node}) } else { json!({"board.write": node}) };
        let answer = s.operator(cmd).unwrap();
        let answer = answer.as_object().and_then(|o| o.values().next()).cloned().unwrap();
        assert_eq!(answer["withdrawn"], true);
        let c = s.card(CARD);
        assert!(c.draft.is_none() && !c.recap && plan_ask(&s).is_none(), "the recap is withdrawn");
        assert_eq!(s.messages(CARD).len(), said, "a write posts nothing");
        assert!(!s.owed(BUILDER), "a write wakes nobody");
        assert!(s.operator(json!({"approve": {"card": CARD}})).is_err());
    }
}

// A card cut into several plans each deliverable on its own board; a card with one plans on the card's.
#[test]
fn a_cut_cards_plan_is_its_current_deliverables_own_board() {
    let mut s = Sim::new();
    start(&mut s);
    write(&mut s, "MySQL", "the card's drawing");
    cut(&mut s, &["Engine", "Window"]);
    approve_outline(&mut s);
    assert!(refused(&mut s, plan_recap()).contains("it holds no node"), "the card's board is not Engine's plan");

    let mut s = Sim::new();
    start(&mut s);
    write(&mut s, "MySQL", "bills");
    approve_outline(&mut s);
    s.turn(BUILDER, plan_recap());
    let c = s.card(CARD);
    let approved = c.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).expect("approved");
    assert_eq!((c.stage, approved.text.as_str()), (Stage::Build, "### MySQL\n\n#### bills"));
}

// A compact `card.show` leaves a board's node texts out, as it leaves plan texts out; the full one keeps them.
#[test]
fn a_compact_card_show_leaves_node_texts_out() {
    let mut s = Sim::new();
    start(&mut s);
    draw_plan(&mut s);
    let compact = s.operator(json!({"card.show": {"card": CARD}})).unwrap()["card.show"].clone();
    let node = &compact["board"][1]["nodes"][0];
    assert_eq!(
        (node["name"].as_str(), node.get("text"), node["links"][0].as_str()),
        (Some("totals"), None, Some("Bills page"))
    );
    let full = s.operator(json!({"card.show": {"card": CARD, "full": true}})).unwrap()["card.show"].clone();
    assert_eq!(full["board"][1]["nodes"][0]["text"], " Sums a month. ");
}

#[test]
fn layers_are_stored_and_rendered_in_top_down_stack_order() {
    let mut s = Sim::new();
    start(&mut s);
    let bottom_up = [
        ("Third party", "Stripe"),
        ("Redis", "SessionKey"),
        ("MySQL", "invoices"),
        ("Concurrency", "WorkerLock"),
        ("Service", "Billing"),
        ("Validation", "InvoiceInput"),
        ("Route / Network", "POST /invoices"),
        ("UI controller", "useInvoices"),
        ("UI", "InvoicesPage"),
    ];
    for (layer, name) in bottom_up {
        write(&mut s, layer, name);
    }
    write(&mut s, "Redis", "SessionKey");
    write(&mut s, "DuckDB", "LedgerParquet");
    let expected = [
        "UI",
        "UI controller",
        "Route / Network",
        "Validation",
        "Service",
        "Concurrency",
        "Redis",
        "MySQL",
        "DuckDB",
        "Third party",
    ];
    let card = s.card(CARD);
    let stored: Vec<&str> = card.whiteboard.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(stored, expected);
    let words = card.whiteboard.words();
    let headings: Vec<&str> = words.lines().filter_map(|line| line.strip_prefix("### ")).collect();
    assert_eq!(headings, expected);

    let mut ci = Whiteboard::default();
    ci.write("third party", node("Ext")).unwrap();
    ci.write("CustomStore", node("Blob")).unwrap();
    ci.write("ui", node("View")).unwrap();
    let ci_names: Vec<&str> = ci.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(ci_names, ["ui", "CustomStore", "third party"]);
}

#[test]
fn existing_unsorted_boards_render_top_down_on_read() {
    let mut s = Sim::new();
    start(&mut s);
    cut(&mut s, &["Engine", "Window"]);
    approve_outline(&mut s);
    let unsorted = board(&[
        ("Third party", &["Stripe"]),
        ("Redis", &["Cache"]),
        ("MySQL", &["Users"]),
        ("Concurrency", &["Mutex"]),
        ("UI", &["Page"]),
    ]);
    let expected = ["UI", "Concurrency", "Redis", "MySQL", "Third party"];
    let card = s.state.cards.get_mut(&mork_types::CardId::new(CARD)).unwrap();
    card.whiteboard = unsorted.clone();
    card.plan.as_mut().unwrap().deliverables[0].whiteboard = unsorted;

    let words = s.card(CARD).whiteboard.words();
    let headings: Vec<&str> = words.lines().filter_map(|line| line.strip_prefix("### ")).collect();
    assert_eq!(headings, expected);

    let room = mork_core::views::place::place(&s.state, CARD, Some(0), &Outside::default(), s.ctx());
    let room_layers: Vec<&str> = room.whiteboard.layers.iter().map(|l| l.name.as_str()).collect();
    let plan = room.plan.unwrap();
    let deliv_layers: Vec<&str> =
        plan.deliverables[0].deliverable.whiteboard.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(room_layers, expected);
    assert_eq!(deliv_layers, expected);

    let shown = show(&mut s);
    let names =
        |v: &Value| v.as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(&shown["board"]), expected);
    assert_eq!(names(&shown["deliverables"][0]["board"]), expected);
}
