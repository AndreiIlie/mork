//! Every card gives its seats' questions and blockers, its non-visual outline approval and its red triage ask to its
//! project's orchestrator (fac-982); actionable engine asks stay the operator's and request mechanical help.

use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::ask::{Ask, AskKind};
use mork_types::card::Card;
use mork_types::orchestrator::{OrchestratorAsk, OrchestratorEvent, OrchestratorWhat};
use mork_types::reply::Intent;
use mork_types::state::{Message, MessageKind, Sender};
use mork_types::{CardId, Command, ProjectId};
use serde_json::json;

use crate::decide::Decision;
use crate::state::{Change, State};

/// Whether `a` is its card's project's orchestrator's to answer (fac-982): a seat's question or blocker, a non-visual
/// card's outline or plan approval, and a red triage ask. It reads the ask's kind and the card, never a stored mark.
pub(crate) fn routed(a: &Ask, card: &Card) -> bool {
    match a.kind {
        AskKind::Answer | AskKind::Blocked => true,
        AskKind::ApproveBrief => !card.visual,
        AskKind::Triage => card.triage.as_ref().is_some_and(|t| t.ask == a.id && t.flagged()),
        AskKind::Merge | AskKind::ApprovePr | AskKind::Done | AskKind::Stuck | AskKind::Checks => false,
        AskKind::Error | AskKind::Cut | AskKind::Held | AskKind::Alarm | AskKind::Token => false,
        AskKind::NewPr | AskKind::Door | AskKind::Mock => false,
    }
}

/// Whether `a` is the operator's alone, never given and never an orchestrator's (fac-258, fac-636, fac-982).
pub(crate) fn reserved(a: &Ask, card: Option<&Card>) -> bool {
    match a.kind {
        AskKind::Mock | AskKind::Merge | AskKind::ApprovePr | AskKind::Door | AskKind::Held => true,
        AskKind::ApproveBrief => card.is_some_and(|c| c.visual),
        AskKind::Answer | AskKind::Done | AskKind::Stuck | AskKind::Checks | AskKind::Blocked => false,
        AskKind::Error | AskKind::Cut | AskKind::Alarm | AskKind::Token | AskKind::NewPr | AskKind::Triage => false,
    }
}

/// Gives each newly opened routed ask to its card's project's orchestrator, without a desktop notice.
pub fn give_opened(state: &State, d: &mut Decision, now: i64) {
    let mut to_give = Vec::new();
    for c in &d.changes {
        let Change::AddOrchestratorEvent(OrchestratorEvent {
            what: OrchestratorWhat::AskOpened(opened), project, ..
        }) = c
        else {
            continue;
        };
        let Some(a) = last_put(&d.changes, opened).filter(|a| a.open && !a.given) else { continue };
        let Some(card) = a.card.as_ref().and_then(|id| card(state, &d.changes, id)) else { continue };
        if routed(a, card) {
            to_give.push((project.clone(), Ask { notice: false, ..a.clone() }));
        }
    }
    for (seq, (project, a)) in (next_stream(state, &d.changes)..).zip(to_give) {
        d.intents.retain(|i| !matches!(i, crate::decide::Intent::Notify { ask } if *ask == a.id));
        d.journal("give", a.card.as_ref().map(|c| c.as_str()), json!({"ask": a.id.as_str()}));
        let given = super::streams::given(&a, seq, now, project, |k| super::streams::decided(state, &d.changes, k));
        d.changes.extend(given);
    }
}

fn next_stream(state: &State, changes: &[Change]) -> u64 {
    changes
        .iter()
        .filter_map(|c| if let Change::AddOrchestratorEvent(e) = c { Some(e.seq + 1) } else { None })
        .fold(state.orchestrator_next, u64::max)
}

/// Posts a waking request for each actionable engine ask a card opens, after its stream line.
pub fn request_opened(state: &State, d: &mut Decision, now: i64) {
    let next_message = d
        .changes
        .iter()
        .filter_map(|c| if let Change::AddMessage(m) = c { Some(m.seq + 1) } else { None })
        .fold(state.next_seq, u64::max);
    let next_stream = next_stream(state, &d.changes);
    for (i, (project, mut m)) in requests(state, &d.changes, now).into_iter().enumerate() {
        m.seq = next_message + i as u64;
        let id = CardId::new(m.place.as_str());
        d.changes.push(Change::AddOrchestratorEvent(OrchestratorEvent {
            seq: next_stream + i as u64,
            time: now,
            project,
            what: super::streams::message(&m, Some(id.clone())),
        }));
        d.journal("message", Some(id.as_str()), json!({"place": m.place, "seq": m.seq, "from": "engine", "to": m.to}));
        d.intents.push(crate::decide::Intent::WriteRecord { card: id });
        d.changes.push(Change::AddMessage(m));
    }
}

fn requests(state: &State, changes: &[Change], now: i64) -> Vec<(ProjectId, Message)> {
    let mut out = Vec::new();
    for c in changes {
        let Change::AddOrchestratorEvent(OrchestratorEvent {
            what: OrchestratorWhat::AskOpened(opened), project, ..
        }) = c
        else {
            continue;
        };
        let Some(a) = last_put(changes, opened).filter(|a| a.open && !a.given) else { continue };
        let Some(card) = a.card.as_ref().and_then(|id| card(state, changes, id)) else { continue };
        let commands = answers(state, changes, a, opened, card);
        if commands.is_empty() {
            continue;
        }
        let text = format!(
            "Handle engine ask {}: {}\n\nThe ask stays the operator's and is not given to you. Answer it with a command, not a message. Commands for `mork ctl --json`:\n{}",
            opened.ask,
            opened.text,
            commands.join("\n")
        );
        let mut m = super::message(
            state,
            card.id.as_str(),
            Sender::Engine,
            Some("orchestrator"),
            MessageKind::Request,
            &text,
            now,
        );
        m.headline = "Handle an engine ask".to_owned();
        m.intent = Some(Intent::Request);
        out.push((project.clone(), m));
    }
    out
}

fn answers(state: &State, changes: &[Change], a: &Ask, opened: &OrchestratorAsk, card: &Card) -> Vec<String> {
    if !matches!(
        a.kind,
        AskKind::Error | AskKind::Cut | AskKind::Stuck | AskKind::Checks | AskKind::Held | AskKind::Alarm
    ) {
        return Vec::new();
    }
    let action = a.action.as_ref().and_then(|id| {
        changes
            .iter()
            .rev()
            .find_map(|c| if let Change::PutAction(x) = c { (x.id == *id).then_some(&**x) } else { None })
            .or_else(|| state.actions.get(id))
    });
    if action
        .is_some_and(|a| matches!(a.what, ActionWhat::Merge { .. } | ActionWhat::MoveBase { .. } | ActionWhat::Door(_)))
    {
        return Vec::new();
    }
    opened
        .answers
        .iter()
        .filter(|o| {
            if matches!(o.command, Command::Resume { .. } | Command::Fresh { .. }) {
                card.stage.is_live()
            } else if matches!(o.command, Command::ActionRetry { .. } | Command::ActionDrop { .. }) {
                action.is_some_and(|a| a.status == ActionStatus::Held)
            } else {
                matches!(o.command, Command::Ack { .. })
                    && (a.kind == AskKind::Alarm && a.action.is_none()
                        || a.kind == AskKind::Error && !card.stage.is_live())
            }
        })
        .map(|o| json!(o.command).to_string())
        .collect()
}

fn last_put<'c>(changes: &'c [Change], opened: &OrchestratorAsk) -> Option<&'c Ask> {
    changes.iter().rev().find_map(|c| if let Change::PutAsk(a) = c { (a.id == opened.ask).then_some(a) } else { None })
}

fn card<'s>(state: &'s State, changes: &'s [Change], id: &CardId) -> Option<&'s Card> {
    let put = changes
        .iter()
        .rev()
        .find_map(|c| if let Change::PutCard(x) = c { (x.id == *id).then_some(&**x) } else { None });
    put.or_else(|| state.cards.get(id))
}
