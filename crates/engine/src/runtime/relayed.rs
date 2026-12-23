// A command relayed from a sandbox: run as its builder, its outcome saved with its effect, and a repeat of the same
// request answered from there.

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mork_core::decide::{Decision, Event};
use mork_core::messages::requests::agent_of;
use mork_core::state::Change;
use mork_types::Command;
use mork_types::action::ActionWhat;
use mork_types::door::{is_read, status};
use mork_types::protocol::{ErrorBody, ErrorCode, Request};
use mork_types::relay::Outcome;
use mork_types::reply::Role;
use mork_types::state::{AgentStatus, Sender};
use serde_json::{Value, json};

use super::Engine;
use crate::clock;
use crate::relay::{Relayed, Serving};
use crate::sockets::Conn;

type Answer = Result<Value, ErrorBody>;

/// The living sandbox's open port, and the changing command of its relay being decided.
#[derive(Debug, Default)]
pub struct RelayRt {
    pub serving: Option<Serving>,
    // The last try to open it that failed.
    failed: Option<Instant>,
    by: Option<Relayed>,
}

fn refused(words: impl Into<String>) -> Answer {
    Err(ErrorBody::new(ErrorCode::Refused, words))
}

// The door's reads change nothing, though their command is one that acts.
fn changes_something(cmd: &Command) -> bool {
    cmd.acts_outward() && !matches!(cmd, Command::Door { op, .. } if is_read(op))
}

impl Engine {
    /// Opens the living sandbox's port, on a reload's `kept` listener when there is one, and closes a gone one's.
    pub(super) fn follow_relay(&mut self, kept: Option<TcpListener>) {
        let want = mork_core::sandbox::relayed(&self.state).map(|(s, vm)| (s.clone(), vm.name.clone()));
        let open = self.relay.serving.as_ref().map(|s| s.sandbox.clone());
        if open == want.as_ref().map(|(_, name)| name.clone()) {
            return;
        }
        if let Some(gone) = self.relay.serving.take() {
            gone.close();
        }
        let Some((sandbox, _)) = want else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        super::startup::forward(rx, self.tx.clone());
        match Serving::open(&sandbox, kept, Arc::clone(&self.shared), tx) {
            Ok(serving) => (self.relay.serving, self.relay.failed) = (Some(serving), None),
            Err(e) => {
                if self.relay.failed.replace(clock::instant()).is_none() {
                    self.log(&format!("{}'s sandbox can't reach Mork on port {}: {e}", sandbox.card, sandbox.port));
                }
            }
        }
    }

    pub(super) fn relay_tick(&mut self) {
        if self.relay.failed.is_some_and(|at| clock::elapsed(at) >= Duration::from_secs(5)) {
            self.follow_relay(None);
        }
    }

    pub(super) fn relayed(&mut self, conn: &Arc<Conn>, req: Request, by: Relayed) {
        let id = req.id;
        if let Some(answer) = self.relayed_answer(conn, req, by) {
            conn.answer(id, answer);
        }
    }

    fn relayed_answer(&mut self, conn: &Arc<Conn>, req: Request, by: Relayed) -> Option<Answer> {
        // A connection accepted just before the port closed.
        if !mork_core::sandbox::relayed(&self.state).is_some_and(|(_, vm)| vm.name == by.sandbox) {
            return Some(refused("this sandbox is being removed: its card has ended"));
        }
        match self.store.relay_outcome(&by.key()) {
            Ok(None) => {}
            Ok(Some(o)) if o.hash != by.hash => {
                let words = format!("request {} was already used for another command", by.request);
                return Some(Err(ErrorBody::new(ErrorCode::Invalid, words)));
            }
            Ok(Some(o)) => return self.replayed(conn, req.id, o.answer),
            // Whether it ran isn't known, so it must not run: the relay asks again.
            Err(e) => return Some(Err(ErrorBody::new(ErrorCode::Recovering, e.to_string()))),
        }
        let cmd = Command::parse(&req.cmd).ok();
        if let Some(why) = cmd.as_ref().and_then(mork_core::sandbox::refused_in_vm) {
            return Some(refused(why));
        }
        let key = agent_of(&by.card, Role::Builder).key;
        let Some(builder) = self.state.agents.get(&key) else {
            return Some(refused(format!("{} has no builder yet", by.card)));
        };
        let job = if let AgentStatus::Working { job } = &builder.status { Some(job.clone()) } else { None };
        self.relay.by = cmd.filter(changes_something).map(|_| by);
        let answer = self.request(conn, req, Some(Sender::Agent(key)), job);
        self.relay.by = None;
        answer
    }

    /// As [`Engine::apply`], for the decision that answers a command: a relayed one's outcome commits with it.
    pub(super) fn apply_answering(&mut self, event: &Event) -> Decision {
        self.load_wanted(event);
        let now = clock::now_ms();
        let d = self.decide(event, now);
        self.commit_answering(d, now)
    }

    pub(super) fn commit_answering(&mut self, mut d: Decision, now: i64) -> Decision {
        let answer = d.answer.clone().unwrap_or_else(|| Ok(json!({})));
        // Refused and without effect: a repeat is judged anew.
        let moot = answer.is_err() && !d.changes.iter().any(Change::is_stored);
        if let Some(by) = self.relay.by.as_ref().filter(|_| !moot) {
            let outcome = Outcome { id: by.key(), hash: by.hash.clone(), answer };
            d.changes.push(Change::PutRelayOutcome(Box::new(outcome)));
        }
        self.commit_decided(d, now)
    }

    // What the first try was told, or how the action it started stands by now.
    fn replayed(&mut self, conn: &Arc<Conn>, req: u64, answer: Answer) -> Option<Answer> {
        let Ok(v) = &answer else { return Some(answer) };
        let action = v.as_object().and_then(|o| o.values().next()).and_then(|x| x["action"].as_str());
        let Some(id) = action.map(str::to_owned) else { return Some(answer) };
        if !self.state.actions.contains_key(id.as_str()) {
            let ids = std::collections::BTreeSet::from([mork_types::ActionId::new(&id)]);
            match self.store.actions_of(&ids) {
                Ok(actions) => self.state.take_actions(actions),
                Err(e) => return Some(Err(ErrorBody::new(ErrorCode::Recovering, e.to_string()))),
            }
        }
        let Some(a) = self.state.actions.get(id.as_str()) else { return Some(answer) };
        match &a.what {
            ActionWhat::Door(_) if mork_core::door::status_of(a) == status::UNDER_WAY => {
                let id = a.id.clone();
                self.door_wait(conn, req, id, clock::instant());
                None
            }
            ActionWhat::Door(_) => Some(Ok(mork_core::door::answer(a))),
            what if super::actions::board_write(what) => Some(self.board_answer(v)),
            _ => Some(answer),
        }
    }
}
