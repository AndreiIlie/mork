use std::net::{Ipv4Addr, TcpListener};

use mork_core::decide::{self, Ctx, Decision, Event};
use mork_core::lifecycle::start::port_range;
use mork_core::state::{Change, State};

pub(super) fn decide(state: &State, event: &Event, ctx: Ctx<'_>) -> Decision {
    let decision = decide::decide(state, event, ctx);
    if !decision.changes.iter().any(|change| claims_busy_port(state, change)) {
        return decision;
    }
    // Take one snapshot after a failed probe, so exhausting the range takes only one more decision.
    let unavailable_ports =
        port_range(&ctx.config.mork.port_range).into_iter().flatten().filter(|&p| busy(p)).collect();
    decide::decide(state, event, Ctx { unavailable_ports: &unavailable_ports, ..ctx })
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
