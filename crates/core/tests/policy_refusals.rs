// fac-827: a child's policy refusal reports to its parent, never an error ask, and moves its engine pair off that CLI.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::Sim;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::ask::AskKind;
use mork_types::config::{Cli, Effort};
use mork_types::cost::Selection;
use mork_types::state::{AgentStatus, Choice, Owed, Sender};
use mork_types::usage::{Limit, Stance};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const R1: &str = "web-1/researcher-1";
const SOL: &str = "gpt-6.2-sol";
const CYBER: &str =
    "This content was flagged for possible cybersecurity risk. If this seems wrong, try rephrasing your request.";

// Researchers score SOL on Codex first, then `extra` rows, every pool priced.
fn sim(extra: &[Value]) -> Sim {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.price_pool("claude live", 200);
    s.price_pool("agy gemini", 200);
    s.scores = common::scores_with(extra);
    s
}

fn row(cli: &str, model: &str, effort: &str, elo: f64) -> Value {
    json!({"seat": "researcher.code", "cli": cli, "model": model, "effort": effort, "elo": elo, "price": 1})
}

fn opus() -> Value {
    row("claude", "claude-opus-5-5", "high", 990.0)
}

fn spawn(s: &mut Sim) {
    let task = json!({"spawn": {"card": CARD, "role": "researcher", "task": "Look", "difficulty": "code=3.0"}});
    s.cmd(Sender::Agent(BUILDER.into()), task).unwrap();
}

fn engine(cli: Cli, model: &str, effort: Effort) -> Choice {
    let account = (cli == Cli::Claude).then(|| "live".into());
    Choice { cli, account, model: model.into(), effort, by: mork_core::agents::choice::ENGINE.into() }
}

// `key`'s turn on Codex SOL, refused by its provider's cyber policy.
fn refused(s: &mut Sim, key: &str, words: &str) {
    let id = s.turn_started(key);
    let selection = Some(Selection { cli: Cli::Codex, model: SOL.into(), effort: Effort::Xhigh });
    let session = SessionSeen { started: true, policy_refused: true, selection, ..Default::default() };
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Err(words.into()), session } });
}

fn retry(s: &mut Sim) {
    let say =
        json!({"say": {"place": format!("{R1}/dm"), "to": "researcher-1", "text": "Try again", "kind": "request"}});
    s.cmd(Sender::Agent(BUILDER.into()), say).unwrap();
    assert_eq!(s.state.agents[R1].owed, Some(Owed::Wake));
}

fn error_asks(s: &Sim) -> usize {
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).count()
}

fn report(s: &Sim) -> String {
    let from = Sender::Agent(R1.into());
    s.messages(CARD).into_iter().rfind(|m| m.from == from).map(|m| m.text).unwrap_or_default()
}

fn choice_whys(s: &Sim) -> Vec<Value> {
    s.journal.iter().filter(|(_, kind, _, _)| kind == "seat.choice").map(|(_, _, _, d)| d["why"].clone()).collect()
}

#[test]
fn an_engine_chosen_child_refused_on_codex_reports_despite_another_models_limit() {
    let mut s = sim(&[opus()]);
    spawn(&mut s);
    // The builder owes nothing of its own, so only the report wakes it.
    s.state.agents.get_mut(BUILDER).unwrap().owed = None;
    assert!(!s.owed(BUILDER));
    let limit = Limit {
        cli: Cli::Codex,
        account: None,
        bucket: "gpt-6.2-astra".into(),
        window: "5h".into(),
        percent: Some(100),
        resets_at: Some(s.now / 1000 + 3600),
        reached: true,
        seen_ms: s.now,
    };
    s.state.limits.insert(limit.key(), limit);
    refused(&mut s, R1, CYBER);

    assert_eq!(error_asks(&s), 0);
    let a = &s.state.agents[R1];
    assert!(matches!(a.status, AgentStatus::Error { .. }), "{:?}", a.status);
    assert_eq!(a.refused_clis, [Cli::Codex].into());
    assert_eq!(a.pending, Some(engine(Cli::Claude, "claude-opus-5-5", Effort::High)));
    assert_eq!(choice_whys(&s).last(), Some(&json!("policy refused")));
    assert_eq!(
        report(&s),
        "researcher-1 was refused by Codex's content policy: This content was flagged for possible cybersecurity risk. \
         If this seems wrong, try rephrasing your request. Its next turn runs on Claude claude-opus-5-5 high. \
         Message it to retry it."
    );
    assert!(s.owed(BUILDER));

    // The parent's message retries it; a later re-choice, its Claude pool closed, still leaves Codex out.
    retry(&mut s);
    s.scores = common::scores_with(&[opus(), row("agy", "gemini-4-neon", "high", 980.0)]);
    s.state.stances.get_mut("claude live").unwrap().stance = Stance::Skip;
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[R1].pending, Some(engine(Cli::Agy, "gemini-4-neon", Effort::High)));
    assert_eq!(choice_whys(&s).last(), Some(&json!("pool closed")));
}

#[test]
fn an_operator_picked_child_keeps_its_pair_and_its_report_says_so() {
    let mut s = sim(&[opus()]);
    spawn(&mut s);
    let pick = json!({"pick": {"agent": R1, "cli": "codex", "model": SOL, "effort": "xhigh"}});
    s.operator(pick).unwrap();
    s.journal.clear();
    refused(&mut s, R1, CYBER);

    let a = &s.state.agents[R1];
    assert_eq!(
        (a.pending.clone(), a.choice.as_ref().map(|c| (c.cli, c.by.as_str()))),
        (None, Some((Cli::Codex, "operator")))
    );
    assert_eq!(a.refused_clis, [Cli::Codex].into());
    assert!(choice_whys(&s).is_empty());
    assert!(
        report(&s).contains("Its pair stays: it is the operator's pick. Message it to retry it."),
        "{}",
        report(&s)
    );
    assert_eq!(error_asks(&s), 0);
    retry(&mut s);
    s.apply(Event::Tick);
    assert!(s.owed(R1));
}

#[test]
fn an_orchestrator_picked_child_keeps_its_pair_and_its_report_names_it() {
    let mut s = sim(&[opus()]);
    spawn(&mut s);
    let pick = json!({"pick": {"agent": R1, "cli": "codex", "model": SOL, "effort": "xhigh"}});
    s.cmd(Sender::Orchestrator("web".into()), pick).unwrap();
    s.journal.clear();
    refused(&mut s, R1, CYBER);

    let a = &s.state.agents[R1];
    assert_eq!(
        (a.pending.clone(), a.choice.as_ref().map(|c| (c.cli, c.by.as_str()))),
        (None, Some((Cli::Codex, "orchestrator:web")))
    );
    assert_eq!(a.refused_clis, [Cli::Codex].into());
    assert!(choice_whys(&s).is_empty());
    assert!(
        report(&s).contains("Its pair stays: it is orchestrator:web's pick. Message it to retry it."),
        "{}",
        report(&s)
    );
    assert_eq!(error_asks(&s), 0);
}

#[test]
fn a_refused_child_waits_for_another_cli_before_running_its_requested_retry() {
    let mut s = sim(&[opus()]);
    s.state.stances.get_mut("claude live").unwrap().stance = Stance::Skip;
    spawn(&mut s);
    refused(&mut s, R1, "");

    let a = &s.state.agents[R1];
    assert_eq!((a.pending.clone(), a.choice.as_ref().map(|c| c.cli)), (None, Some(Cli::Codex)));
    assert_eq!(
        report(&s),
        "researcher-1 was refused by Codex's content policy. No other CLI is open. Message it to retry it."
    );
    assert_eq!(error_asks(&s), 0);
    retry(&mut s);
    s.apply(Event::Tick);
    assert!(!s.owed(R1));
    assert_eq!(s.state.agents[R1].owed, Some(Owed::Wake));
    assert_eq!(s.state.agents[R1].pending, None);

    s.state.agents.get_mut(BUILDER).unwrap().owed = None;
    spawn(&mut s);
    s.turn("web-1/researcher-2", common::reply("reported", "Done"));
    assert!(s.owed(BUILDER), "a retry waiting for an alternate CLI cannot hold a sibling's report");

    s.state.stances.get_mut("claude live").unwrap().stance = Stance::Burn;
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[R1].pending, Some(engine(Cli::Claude, "claude-opus-5-5", Effort::High)));
    assert_eq!(choice_whys(&s).last(), Some(&json!("policy refused")));
    assert!(s.owed(R1));
    s.turn_started(R1);
    assert_eq!(s.state.agents[R1].choice, Some(engine(Cli::Claude, "claude-opus-5-5", Effort::High)));
}

#[test]
fn a_refused_builder_still_raises_the_red_error_ask() {
    let mut s = sim(&[opus()]);
    s.state.agents.get_mut(BUILDER).unwrap().owed = Some(Owed::Wake);
    refused(&mut s, BUILDER, CYBER);

    assert_eq!(error_asks(&s), 1);
    assert!(s.state.agents[BUILDER].refused_clis.is_empty());
}
