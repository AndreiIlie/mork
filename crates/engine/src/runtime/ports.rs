// What the host says before a decision: its busy ports, and the Git config of the checkout a container card would land in.

use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;

use mork_core::decide::{self, Ctx, Decision, Event};
use mork_core::lifecycle::start::port_range;
use mork_core::state::{Change, State};
use mork_types::config::Config;
use mork_types::{CardId, Command};

use crate::git::checkout;
use crate::paths::Home;

pub(super) fn decide(state: &State, home: &Home, event: &Event, ctx: Ctx<'_>) -> Decision {
    let refused = checkout_refused(state, home, event, ctx.config);
    let ctx = Ctx { checkout_refused: refused.as_deref(), ..ctx };
    let decision = decide::decide(state, event, ctx);
    if !decision.changes.iter().any(|change| claims_busy_port(state, change)) {
        return decision;
    }
    // Take one snapshot after a failed probe, so exhausting the range takes only one more decision.
    let unavailable_ports =
        port_range(&ctx.config.mork.port_range).into_iter().flatten().filter(|&p| busy(p)).collect();
    decide::decide(state, event, Ctx { unavailable_ports: &unavailable_ports, ..ctx })
}

// Read for a `start` of a full card in a project with containers, whose landing would run Git there.
fn checkout_refused(state: &State, home: &Home, event: &Event, config: &Config) -> Option<String> {
    let Event::Command { cmd: Command::Start { card, mode, .. }, .. } = event else { return None };
    if *mode == Some(mork_types::card::Mode::Report) {
        return None;
    }
    // Named as the start itself takes it, in lower case.
    let board = state.board.get(&CardId::new(card.as_str().to_lowercase()))?;
    let project = config.projects.get(&board.project)?;
    let looked = project.container.as_ref().map(|_| checkout::trusted(home, Path::new(&project.repo)))?;
    looked.err().map(|e| e.to_string())
}

fn claims_busy_port(state: &State, change: &Change) -> bool {
    if let Change::PutSandbox(s) = change {
        return state.sandboxes.get(&s.card).is_none_or(|prior| prior.port != s.port) && busy(s.port);
    }
    let Change::PutCard(card) = change else { return false };
    if !card.stage.is_live() {
        return false;
    }
    let prior = state.cards.get(&card.id).filter(|c| c.stage.is_live() && c.run == card.run);
    let preview = card.port.filter(|&p| prior.and_then(|c| c.port) != Some(p));
    let mock = card.mock.and_then(|m| m.port).filter(|&p| prior.and_then(|c| c.mock?.port) != Some(p));
    preview.into_iter().chain(mock).any(busy)
}

fn busy(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
}
