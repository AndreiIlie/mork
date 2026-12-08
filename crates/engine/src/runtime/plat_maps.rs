// The plat maps open in windows (fac-946), kept in memory as the mock hosts are: a card's walled plat serve runs while a
// window's connection holds its map open, and a reload or restart of the app ends them all.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mork_core::lifecycle::card_exact_or_lowercase;
use mork_core::lifecycle::start::{live_card_ports, port_range};
use mork_types::CardId;
use mork_types::ask::AskKind;
use mork_types::job::JobSpec;
use mork_types::protocol::{ErrorBody, ErrorCode};
use serde_json::{Value, json};

use super::Engine;
use super::work::Plan;
use crate::jobs::preview::{self as worker, Said, Worker};
use crate::sockets::Conn;
use crate::{clock, random};

// plat serve's exit when its port is taken: one more port is tried.
const PORT_TAKEN: i32 = 98;

/// Each card's map host, while a window holds it.
#[derive(Default)]
pub struct PlatMaps {
    hosts: BTreeMap<CardId, Host>,
}

struct Host {
    port: u16,
    worker: Worker,
    said: Said,
    // The sha256 of the served copy's plan, as the last open wrote it; none when it holds no plan.
    plan: Option<String>,
    // plat printed its port: the opens waiting on it are answered.
    serving: bool,
    // Started again after its first port was taken: no other port is tried.
    retried: bool,
    // The connections holding the map open, and the opens waiting for it to serve.
    holds: BTreeSet<u64>,
    waiting: Vec<(Arc<Conn>, u64)>,
}

fn refused(why: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, why)
}

impl Engine {
    /// `plat.map`: the operator's window opens a live plat card's map, its served copy written afresh and its host
    /// started when none runs, answered once plat serves; or closes it, its host stopping once no window holds it.
    pub(super) fn plat_map(
        &mut self,
        conn: &Arc<Conn>,
        id: u64,
        card: &CardId,
        open: bool,
    ) -> Option<Result<Value, ErrorBody>> {
        let card = card_exact_or_lowercase(&self.state, card.as_str()).map_or_else(|| card.clone(), |c| c.id.clone());
        if !open {
            self.plat_map_release(&card, conn.id);
            return Some(Ok(json!({"plat.map": {"card": card, "open": false}})));
        }
        if let Err(why) = self.plat_map_hold(&card, conn.id) {
            return Some(Err(refused(why)));
        }
        let host = self.plat_maps.hosts.get_mut(&card)?;
        if host.serving {
            return Some(Ok(opened(&card, host)));
        }
        host.waiting.push((Arc::clone(conn), id));
        None
    }

    // The served copy written afresh and the connection's hold taken, the host started when none runs.
    fn plat_map_hold(&mut self, card: &CardId, conn: u64) -> Result<(), String> {
        let c = self.card(card)?;
        if !c.plat || !c.stage.is_live() {
            return Err(format!("{card} isn't a live plat card"));
        }
        let project = self.project(&c.project)?;
        let clone = self.clone_dir(card.as_str()).display().to_string();
        let asks = self.state.asks.values();
        let offer = asks.filter(|a| a.open && a.card.as_ref() == Some(card)).any(|a| a.kind == AskKind::ApproveBrief);
        // An approved plan stays the offered snapshot until its stamp writes the stamped plan.
        let offer = offer || mork_core::lifecycle::plat::stamp_pending(&self.state, card);
        let ends = mork_core::lifecycle::plat::shown_ends(&c);
        let plan = super::plat::write_served(&self.opts.home, (&project, &clone), card.as_str(), offer, &ends)?;
        if !self.plat_maps.hosts.contains_key(card) {
            let host = self.plat_map_start(card, None)?;
            self.plat_maps.hosts.insert(card.clone(), host);
        }
        if let Some(host) = self.plat_maps.hosts.get_mut(card) {
            host.plan = plan;
            host.holds.insert(conn);
        }
        Ok(())
    }

    // A host on a free port, other than one plat found `taken`.
    fn plat_map_start(&self, card: &CardId, taken: Option<u16>) -> Result<Host, String> {
        let c = self.card(card)?;
        let project = self.project(&c.project)?;
        let web = self.bound_web_port.ok_or("the web bridge isn't listening, so no window can show the map")?;
        let port = self.plat_map_port(taken).ok_or("no port of `[mork] port_range` is free for the map")?;
        let clone = self.clone_dir(card.as_str()).display().to_string();
        let plan = super::plat::map_plan(&self.opts.home, card.as_str(), (&c.project, &project), clone, (port, web))?;
        let spec = self.plat_map_spec(plan, port)?;
        let (worker, said) = worker::start_read(self.opts.home.root(), &spec, "plat-map").map_err(|e| e.to_string())?;
        let (holds, waiting) = (BTreeSet::new(), Vec::new());
        Ok(Host { port, worker, said, plan: None, serving: false, retried: taken.is_some(), holds, waiting })
    }

    // A port as a preview's or a mock's is chosen, skipping the running maps' ports and the one plat found taken.
    fn plat_map_port(&self, taken: Option<u16>) -> Option<u16> {
        let mut used: BTreeSet<u16> = live_card_ports(&self.state).map(|(port, _)| port).collect();
        used.extend(self.ctx.config.mork.web_port.into_iter().chain(self.bound_web_port).chain(taken));
        used.extend(self.ctx.config.tunnels.values().map(|t| t.port));
        used.extend(self.plat_maps.hosts.values().map(|h| h.port));
        port_range(&self.ctx.config.mork.port_range)?.find(|p| !used.contains(p) && !super::ports::busy(*p))
    }

    // The host's wall: its plan's places with no `io/` and the shared home read-only, so nothing is writable but the
    // wall's own temporary folders, and TCP to its own port alone.
    fn plat_map_spec(&self, plan: Plan, port: u16) -> Result<JobSpec, String> {
        let now = clock::now_ms();
        let job = random::job_id(now, &plan.owner, &self.opts.home.jobs()).map_err(|e| e.to_string())?;
        let toolchains = self.ctx.project_toolchains(plan.project.as_deref());
        // It has no `io/`: the clone stands in for one, then leaves the writable folders.
        let io = Path::new(&plan.cwd);
        let mut env = self.ctx.env(&job, &plan.owner, None, &toolchains, io);
        for k in ["MORK_JOB", "MORK_AGENT", "MORK_AGENT_SOCK", "MORK_IO"] {
            env.remove(k);
        }
        let mut places = self.ctx.places(io, plan.read_only, plan.read_write, None, &toolchains)?;
        places.read_write.retain(|p| Path::new(p) != io);
        places.read_only.push(places.agent_home.clone());
        let cwd = match plan.clone.zip(plan.project.as_deref()) {
            Some((clone, project)) => self.ctx.show_clone(&mut places, &clone, project, &plan.cwd)?,
            None => plan.cwd.clone(),
        };
        Ok(self.ctx.spec(&job, plan.kind, &plan.owner, plan.argv, &cwd, &places, env, Some(vec![port]), now))
    }

    // The connection's hold on the card's map dropped, an open of its still waiting refused; the host stops once no
    // hold is left.
    fn plat_map_release(&mut self, card: &CardId, conn: u64) {
        let Some(host) = self.plat_maps.hosts.get_mut(card) else { return };
        host.holds.remove(&conn);
        let (gone, kept): (Vec<_>, _) = std::mem::take(&mut host.waiting).into_iter().partition(|(c, _)| c.id == conn);
        host.waiting = kept;
        for (c, id) in gone {
            c.answer(id, Err(refused("the map was closed")));
        }
        if host.holds.is_empty() {
            self.plat_maps.hosts.remove(card);
        }
    }

    /// A connection closed: its holds go, and each map no window holds stops.
    pub(super) fn plat_maps_closed(&mut self, conn: u64) {
        let cards: Vec<CardId> = self.plat_maps.hosts.keys().cloned().collect();
        for card in cards {
            self.plat_map_release(&card, conn);
        }
    }

    /// Ends the hosts of cards no longer live plat cards, answers the opens of hosts that now serve, and tries one more
    /// port for a host whose port was taken, else refuses the opens of a host that ended before serving.
    pub(super) fn plat_maps_tick(&mut self) {
        let cards = &self.state.cards;
        self.plat_maps.hosts.retain(|id, _| cards.get(id).is_some_and(|c| c.plat && c.stage.is_live()));
        let ids: Vec<CardId> = self.plat_maps.hosts.keys().cloned().collect();
        for id in ids {
            self.plat_map_watch(&id);
        }
    }

    fn plat_map_watch(&mut self, id: &CardId) {
        let Some(host) = self.plat_maps.hosts.get_mut(id) else { return };
        if !host.serving && host.said.first().is_some() {
            host.serving = true;
            let answer = opened(id, host);
            for (conn, rid) in host.waiting.drain(..) {
                conn.answer(rid, Ok(answer.clone()));
            }
        }
        let Some(status) = host.worker.exited() else { return };
        let Some(host) = self.plat_maps.hosts.remove(id) else { return };
        let words = host.said.last(Duration::from_millis(500));
        let taken = !host.retried && status.as_ref().is_ok_and(|s| s.code() == Some(PORT_TAKEN));
        let status = status.map_or_else(|e| format!("it couldn't be checked: {e}"), |s| s.to_string());
        if host.serving {
            self.log(&format!("{id}'s map host exited ({status}): {words}"));
            return;
        }
        let again = taken.then(|| self.plat_map_start(id, Some(host.port)));
        let why = match again {
            Some(Ok(again)) => {
                let Host { holds, waiting, plan, .. } = host;
                self.plat_maps.hosts.insert(id.clone(), Host { holds, waiting, plan, ..again });
                return;
            }
            Some(Err(why)) => why,
            None if words.is_empty() => format!("plat serve exited ({status}) before it served the map"),
            None => words,
        };
        for (conn, rid) in host.waiting {
            conn.answer(rid, Err(refused(why.clone())));
        }
    }

    /// Ends every host: the app stops or execs another build, and each window opens its map again.
    pub(super) fn plat_maps_end(&mut self) {
        self.plat_maps.hosts.clear();
    }
}

// The open's answer: where the map is served, whether it shows a plan, and that plan's sha256 as plat reports it.
fn opened(card: &CardId, host: &Host) -> Value {
    json!({"plat.map": {"card": card, "port": host.port, "plan": host.plan.is_some(), "sha256": host.plan}})
}
