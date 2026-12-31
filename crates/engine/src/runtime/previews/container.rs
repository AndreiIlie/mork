// The previews of cards whose seats run in containers: each runs in its builder's container, kept by that container's
// Mini-Mork for as long as this engine's connection to it lasts. A command is answered once the container has.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mork_core::container::clones;
use mork_core::decide::Event;
use mork_core::lifecycle::preview::{self, Action};
use mork_types::card::Card;
use mork_types::mini::{Ask, Peer, Preview, Recorded, Said};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::state::Sender;
use mork_types::{CardId, Command};
use serde_json::{Value, json};

use crate::clock;
use crate::relay::Relayed;
use crate::runtime::Engine;
use crate::sockets::Conn;

type Answer = Result<Value, ErrorBody>;

// How long the container has to start the command, or to end it.
const STARTS: Duration = Duration::from_secs(60);
const STOPS: Duration = Duration::from_secs(20);

/// The previews asked of containers, and those left down, by the container each ended or failed in.
#[derive(Default)]
pub(super) struct Contained {
    runs: BTreeMap<CardId, Run>,
    down: BTreeMap<CardId, String>,
    last: u64,
}

struct Run {
    n: u64,
    container: String,
    since: Instant,
    at: At,
}

enum At {
    // For the command that waits for it, or none when the engine itself starts it.
    Starting(Option<Box<Waits>>),
    Up,
    // With what the `stop` that waits for it is told.
    Stopping(Arc<Conn>, u64, Value),
}

// A command whose effect is decided again and recorded once the preview runs.
struct Waits {
    conn: Arc<Conn>,
    req: u64,
    from: Sender,
    cmd: Command,
    by: Option<Relayed>,
}

fn refused(words: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, words)
}

fn with_running(mut answer: Value, cmd: &Command, running: bool) -> Value {
    if let Some(body) = answer.get_mut(cmd.name()).and_then(Value::as_object_mut) {
        body.insert("running".into(), json!(running));
    }
    answer
}

impl Run {
    // Whoever waits for it is told that it won't be.
    fn given_up(self, why: &str) {
        match self.at {
            At::Starting(Some(w)) => w.conn.answer(w.req, Err(refused(why))),
            At::Stopping(conn, req, answer) => conn.answer(req, Ok(answer)),
            At::Starting(None) | At::Up => {}
        }
    }
}

impl Engine {
    /// `preview` or `demo`, answered at once for a card whose preview runs on the host. None when it waits.
    pub(in crate::runtime) fn preview_request(
        &mut self,
        conn: &Arc<Conn>,
        req: u64,
        card: CardId,
        action: Option<String>,
        demo: bool,
        from: Sender,
    ) -> Option<Answer> {
        let id = mork_core::lifecycle::id_exact_or_lowercase(&self.state, &card);
        if !self.state.cards.get(&id).is_some_and(clones::owns) {
            return Some(self.preview_cmd(card, action, demo, from));
        }
        let done = Action::parse(action.as_deref());
        let cmd = if demo { Command::Demo { card } } else { Command::Preview { card, action } };
        let now = clock::now_ms();
        let d = self.decide(&Event::Command { from: from.clone(), cmd: cmd.clone() }, now);
        let up = self.previews.contained.runs.get(&id).is_some_and(|r| matches!(r.at, At::Up));
        let begins = matches!(done, Ok(Action::Restart)) || (matches!(done, Ok(Action::Start)) && !up);
        if begins && matches!(d.answer, Some(Ok(_))) {
            let by = self.relay_by();
            let waits = Waits { conn: Arc::clone(conn), req, from, cmd, by };
            return self.contained_start(&id, Some(waits)).err().map(|why| Err(refused(why)));
        }
        let answer = self.commit_answering(d, now).answer.unwrap_or_else(|| Ok(json!({})));
        let Ok(told) = answer else { return Some(answer) };
        let told = with_running(told, &cmd, up && done != Ok(Action::Stop));
        if done != Ok(Action::Stop) {
            return Some(Ok(told));
        }
        self.contained_stop(&id, conn, req, told)
    }

    fn contained_stop(&mut self, id: &CardId, conn: &Arc<Conn>, req: u64, told: Value) -> Option<Answer> {
        self.previews.contained.down.remove(id);
        let Some(run) = self.previews.contained.runs.remove(id) else { return Some(Ok(told)) };
        let (n, container) = (run.n, run.container.clone());
        run.given_up("the preview was stopped before it had started");
        // Unreached, it ends there with the connection that asked for it.
        if !self.ask_container(&container, Ask::PreviewStop { n }) {
            return Some(Ok(told));
        }
        let at = At::Stopping(Arc::clone(conn), req, told);
        self.previews.contained.runs.insert(id.clone(), Run { n, container, since: clock::instant(), at });
        None
    }

    // Asks the builder's container for the preview, in place of the one that runs there.
    fn contained_start(&mut self, id: &CardId, waits: Option<Waits>) -> Result<(), String> {
        let c = self.card(id)?;
        let (command, port) = preview::serves(&c, &self.ctx.config).ok_or_else(|| format!("{id} serves no preview"))?;
        if let Some(Run { at: At::Starting(Some(_)), .. }) = self.previews.contained.runs.get(id) {
            return Err(format!("{id}'s preview is being started already: wait for that command, or stop the preview"));
        }
        let within = preview::place(&self.state, &c, &self.ctx.config)?;
        let n = self.previews.contained.last.max(clock::now_ms().unsigned_abs()) + 1;
        let ask = Preview {
            n,
            container: Recorded::of(within),
            port,
            command: command.to_owned(),
            cwd: clones::place(&c.project),
            env: BTreeMap::from([
                ("MORK_CARD".to_owned(), id.to_string()),
                ("MORK_PROJECT".to_owned(), c.project.to_string()),
                ("MORK_PORT".to_owned(), port.to_string()),
            ]),
        };
        let container = within.name.clone();
        if !self.ask_container(&container, Ask::Preview(Box::new(ask))) {
            return Err(format!("{id}'s builder's container can't be reached now: try again"));
        }
        let contained = &mut self.previews.contained;
        contained.last = n;
        contained.down.remove(id);
        let at = At::Starting(waits.map(Box::new));
        if let Some(before) = contained.runs.insert(id.clone(), Run { n, container, since: clock::instant(), at }) {
            before.given_up("another start took its place");
        }
        Ok(())
    }

    /// What a Mini-Mork said of a preview; false for anything else.
    pub(in crate::runtime) fn preview_heard(&mut self, said: &Said) -> bool {
        let (n, down) = match said {
            Said::PreviewUp { n } => (*n, None),
            Said::PreviewDown { n, words } => (*n, Some(words)),
            _ => return false,
        };
        // Of an earlier start, nothing more is waited for.
        let found = self.previews.contained.runs.iter().find(|(_, r)| r.n == n).map(|(id, _)| id.clone());
        let Some((id, run)) = found.and_then(|id| self.previews.contained.runs.remove_entry(&id)) else { return true };
        match (down, run.at) {
            (Some(words), at) => {
                let stopped = matches!(at, At::Stopping(..));
                if !stopped {
                    self.log(&format!("{id}'s preview ended ({words}): it stays down until started again"));
                    self.previews.contained.down.insert(id.clone(), run.container.clone());
                }
                Run { at, ..run }.given_up(&format!("{id}'s preview didn't start: {words}"));
            }
            (None, At::Starting(waits)) => {
                self.previews.contained.runs.insert(id.clone(), Run { at: At::Up, ..run });
                if let Some(waits) = waits {
                    self.preview_begun(&id, *waits);
                }
            }
            (None, at) => {
                self.previews.contained.runs.insert(id, Run { at, ..run });
            }
        }
        true
    }

    // The card may have moved since the command came, so it is decided again; refused now, its preview goes.
    fn preview_begun(&mut self, id: &CardId, waits: Waits) {
        let Waits { conn, req, from, cmd, by } = waits;
        let now = clock::now_ms();
        let d = self.decide(&Event::Command { from, cmd: cmd.clone() }, now);
        let answer = self.commit_relayed(by, d, now).answer.unwrap_or_else(|| Ok(json!({})));
        if answer.is_err() {
            self.contained_end(id);
        }
        conn.answer(req, answer.map(|v| with_running(v, &cmd, true)));
    }

    // Its container is asked to end it, and nobody waits for that.
    fn contained_end(&mut self, id: &CardId) {
        if let Some(run) = self.previews.contained.runs.remove(id) {
            self.ask_container(&run.container, Ask::PreviewStop { n: run.n });
            run.given_up(&format!("{id} serves no preview any more"));
        }
    }

    /// The connection to container `name` ended, and what it kept there with it: started again once there is another.
    pub(in crate::runtime) fn preview_lost(&mut self, name: &str) {
        let lost = self.previews.contained.runs.extract_if(.., |_, r| r.container == name);
        for (_, run) in lost {
            run.given_up("the connection to its container was lost: try again");
        }
    }

    pub(super) fn contained_previews_end(&mut self) {
        for (_, run) in std::mem::take(&mut self.previews.contained.runs) {
            run.given_up("Mork is stopping");
        }
    }

    /// Ends the previews that should run no more, gives up those that take too long, and starts the rest that should run.
    pub(super) fn contained_previews_tick(&mut self) {
        let wanted: Vec<CardId> =
            preview::wanted(&self.state, &self.ctx.config, true).into_iter().map(|(id, ..)| id).collect();
        self.late_previews();
        let over = |(id, r): (&CardId, &Run)| {
            let kept = wanted.contains(id) || matches!(r.at, At::Starting(Some(_)) | At::Stopping(..));
            (!kept).then(|| id.clone())
        };
        let over: Vec<CardId> = self.previews.contained.runs.iter().filter_map(over).collect();
        for id in over {
            self.contained_end(&id);
        }
        let now_in = |id: &CardId| {
            let card = self.state.cards.get(id).filter(|_| wanted.contains(id))?;
            preview::place(&self.state, card, &self.ctx.config).ok().map(|c| c.name.clone())
        };
        let ready: BTreeMap<CardId, String> = wanted.iter().filter_map(|id| Some((id.clone(), now_in(id)?))).collect();
        let contained = &mut self.previews.contained;
        // A replaced container starts afresh.
        contained.down.retain(|id, name| wanted.contains(id) && ready.get(id).is_none_or(|now| now == name));
        let due = |id: &&CardId| !contained.runs.contains_key(*id) && !contained.down.contains_key(*id);
        let due: Vec<CardId> = ready.keys().filter(due).cloned().collect();
        for id in due {
            // One that can't be reached yet is asked at a later tick.
            let _ = self.contained_start(&id, None);
        }
    }

    fn late_previews(&mut self) {
        let late = |r: &Run| {
            let most = match r.at {
                At::Starting(_) => STARTS,
                At::Stopping(..) => STOPS,
                At::Up => return false,
            };
            clock::elapsed(r.since) > most
        };
        let late: Vec<(CardId, Run)> = self.previews.contained.runs.extract_if(.., |_, r| late(r)).collect();
        for (id, run) in late {
            if matches!(run.at, At::Starting(_)) {
                self.log(&format!("{id}'s preview didn't start in time: it stays down until started again"));
                self.ask_container(&run.container, Ask::PreviewStop { n: run.n });
                self.previews.contained.down.insert(id.clone(), run.container.clone());
            }
            run.given_up(&format!("{id}'s preview didn't start in {} s", STARTS.as_secs()));
        }
    }

    /// Where a seat of `card` other than its builder finds the card's preview, by the name of the builder's container.
    pub(in crate::runtime) fn preview_peer(&self, card: &Card, of: &mork_types::container::Container) -> Option<Peer> {
        let builder = clones::builder(&card.id);
        let port = card.port.filter(|_| of.agent != builder && of.candidate.is_none() && of.run == card.run)?;
        let a = self.state.agents.get(&builder)?;
        let container = mork_core::container::of_seat(&self.state, a)?.name.clone();
        Some(Peer { port, container })
    }
}
