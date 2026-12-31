// A command relayed from a container: run as the seat there, its outcome saved with its effect, and a
// repeat of the same request answered from there.

use std::sync::Arc;

use mork_core::decide::{Decision, Event};
use mork_core::state::Change;
use mork_types::Command;
use mork_types::action::ActionWhat;
use mork_types::door::{is_read, status};
use mork_types::protocol::{ErrorBody, ErrorCode, Request};
use mork_types::relay::Outcome;
use mork_types::state::{AgentStatus, Sender};
use serde_json::{Value, json};

use super::Engine;
use crate::clock;
use crate::relay::Relayed;
use crate::sockets::Conn;

type Answer = Result<Value, ErrorBody>;

fn refused(words: impl Into<String>) -> Answer {
    Err(ErrorBody::new(ErrorCode::Refused, words))
}

// The door's reads change nothing, though their command is one that acts.
fn changes_something(cmd: &Command) -> bool {
    cmd.acts_outward() && !matches!(cmd, Command::Door { op, .. } if is_read(op))
}

impl Engine {
    pub(super) fn relayed(&mut self, conn: &Arc<Conn>, req: Request, by: Relayed) {
        let id = req.id;
        if let Some(answer) = self.relayed_answer(conn, req, by) {
            conn.answer(id, answer);
        }
    }

    fn relayed_answer(&mut self, conn: &Arc<Conn>, req: Request, by: Relayed) -> Option<Answer> {
        let Some(key) = mork_core::container::speaker(&self.state, &by.from).cloned() else {
            return Some(refused("this container is no longer in use: its seat has ended"));
        };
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
        if let Some(why) = cmd.as_ref().and_then(mork_core::container::refused_inside) {
            return Some(refused(why));
        }
        let working = self.state.agents.get(&key).map(|a| &a.status);
        let job = if let Some(AgentStatus::Working { job }) = working { Some(job.clone()) } else { None };
        self.relay = cmd.filter(changes_something).map(|_| by);
        let answer = self.request(conn, req, Some(Sender::Agent(key)), job);
        self.relay = None;
        answer
    }

    /// As [`Engine::apply`], for the decision that answers a command: a relayed one's outcome commits with it.
    pub(super) fn apply_answering(&mut self, event: &Event) -> Decision {
        self.load_wanted(event);
        let now = clock::now_ms();
        let d = self.decide(event, now);
        self.commit_answering(d, now)
    }

    /// Whose command is being decided, when it was relayed: for one that is committed only later.
    pub(super) fn relay_by(&self) -> Option<Relayed> {
        self.relay.clone()
    }

    /// As [`Engine::commit_answering`], for a command that `by` relayed some time ago.
    pub(super) fn commit_relayed(&mut self, by: Option<Relayed>, d: Decision, now: i64) -> Decision {
        let before = std::mem::replace(&mut self.relay, by);
        let d = self.commit_answering(d, now);
        self.relay = before;
        d
    }

    pub(super) fn commit_answering(&mut self, mut d: Decision, now: i64) -> Decision {
        let answer = d.answer.clone().unwrap_or_else(|| Ok(json!({})));
        // Refused and without effect: a repeat is judged anew.
        let moot = answer.is_err() && !d.changes.iter().any(Change::is_stored);
        if let Some(by) = self.relay.as_ref().filter(|_| !moot) {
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
