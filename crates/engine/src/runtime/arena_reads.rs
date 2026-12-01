// The Arena's reads (fac-836): tasks, and a start's task and request, are read on a thread and decided on the loop
// with the state as it is; one match's detail answers at once; a side's diff is read from the mirror.

use std::sync::Arc;

use mork_core::arena::{Step, suggest, view};
use mork_core::decide::Event;
use mork_types::CardId;
use mork_types::arena::answer::{ArenaAnswer, DiffAnswer, MatchAnswer};
use mork_types::arena::{Pair, Task};
use mork_types::protocol::{ErrorBody, ErrorCode};
use serde_json::{Value, json};

use super::{Engine, Input};
use crate::arena::tasks::Replay;
use crate::git::mirror;
use crate::random;
use crate::sockets::Conn;
use crate::store::Store;

/// What the replayable tasks were read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// `arena`'s overview.
    Overview,
    /// `arena.start` of the suggestion.
    Start,
}

/// The replayable tasks, read off the loop for a waiting `arena` or `arena.start`.
pub struct Tasks {
    conn: Arc<Conn>,
    id: u64,
    then: Then,
    tasks: Result<Vec<Task>, String>,
}

/// A start's task and request, read off the loop for a waiting `arena.start`, with its two pairs.
pub struct Replayed {
    conn: Arc<Conn>,
    id: u64,
    pairs: (Pair, Pair),
    // The suggestion's start, which a match already replaying its task on its pairs refuses.
    suggested: bool,
    replay: Result<Replay, String>,
}

fn refused(why: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, why)
}

impl Engine {
    /// `arena`: one match's detail at once, or the overview once the tasks are read.
    pub(super) fn arena_read(&self, conn: &Arc<Conn>, id: u64, of: Option<&str>) -> Option<Result<Value, ErrorBody>> {
        if let Some(m) = of {
            return Some(view::detail(&self.state, m).map(|of| json!(MatchAnswer { of })).map_err(refused));
        }
        self.read_tasks(conn, id, Then::Overview);
        None
    }

    /// `arena.start` with no task: the suggestion as it is once the tasks are read, which may differ from the one shown.
    pub(super) fn arena_suggested_start(&self, conn: &Arc<Conn>, id: u64) -> Option<Result<Value, ErrorBody>> {
        self.read_tasks(conn, id, Then::Start);
        None
    }

    fn read_tasks(&self, conn: &Arc<Conn>, id: u64, then: Then) {
        let (path, home, tx, conn) =
            (self.store.path.clone(), self.opts.home.clone(), self.tx.clone(), Arc::clone(conn));
        std::thread::spawn(move || {
            let read = Store::open_read_only(&path).map(|s| crate::arena::tasks::tasks(&s, &home));
            let tasks = read.map_err(|e| e.to_string());
            let _ = tx.send(Input::ArenaTasks(Box::new(Tasks { conn, id, then, tasks })));
        });
    }

    /// The tasks read: the overview answered, or the suggested task's request read for its start.
    pub(super) fn arena_tasks_read(&mut self, read: Tasks) {
        let Tasks { conn, id, then, tasks } = read;
        let tasks = match tasks {
            Ok(tasks) => tasks,
            Err(why) => return conn.answer(id, Err(refused(why))),
        };
        match then {
            Then::Overview => {
                let arena = view::overview(&self.state, self.ctx_now(), tasks);
                conn.answer(id, Ok(json!(ArenaAnswer { arena })));
            }
            Then::Start => match self.suggested(&tasks) {
                Ok((card, deliverable, pairs)) => self.read_replay(&conn, id, (card, deliverable), pairs, true),
                Err(e) => conn.answer(id, Err(e)),
            },
        }
    }

    fn suggested(&self, tasks: &[Task]) -> Result<(CardId, u64, (Pair, Pair)), ErrorBody> {
        let Some(s) = suggest::suggest(&self.state, self.ctx_now(), tasks) else {
            let why = if tasks.is_empty() {
                "Nothing to suggest yet: no landed card has a rated builder."
            } else {
                "No unreplayed task sits at a step where two models trade places."
            };
            return Err(refused(why));
        };
        let [a, b] = s.pairs;
        Ok((s.task.card, s.task.deliverable, (a, b)))
    }

    /// `arena.start` of a named task and two pairs: its task read on a thread, then its match started on the loop.
    pub(super) fn arena_start(
        &self,
        conn: &Arc<Conn>,
        id: u64,
        card: &CardId,
        deliverable: u64,
        pairs: &[String],
    ) -> Option<Result<Value, ErrorBody>> {
        let invalid = |m: String| ErrorBody::new(ErrorCode::Invalid, m);
        let [a, b] = pairs else {
            return Some(Err(invalid("`--pairs` names two pairs, `<cli> <model> <effort>` each".into())));
        };
        match (Pair::parse(a), Pair::parse(b)) {
            (Ok(a), Ok(b)) => self.read_replay(conn, id, (card.clone(), deliverable), (a, b), false),
            (Err(e), _) | (_, Err(e)) => return Some(Err(invalid(e))),
        }
        None
    }

    // A start's task, its request and the mirror's hold on its start commit read on a thread, as the tasks are.
    fn read_replay(
        &self,
        conn: &Arc<Conn>,
        id: u64,
        (card, deliverable): (CardId, u64),
        pairs: (Pair, Pair),
        suggested: bool,
    ) {
        let (path, home, tx, conn) =
            (self.store.path.clone(), self.opts.home.clone(), self.tx.clone(), Arc::clone(conn));
        let files = self.state.board.iter().map(|(id, b)| (id.clone(), b.file.clone())).collect();
        std::thread::spawn(move || {
            let store = Store::open_read_only(&path).map_err(|e| e.to_string());
            let replay = store.and_then(|s| crate::arena::tasks::task(&s, &home, &card, deliverable, &files));
            let _ = tx.send(Input::ArenaReplay(Box::new(Replayed { conn, id, pairs, suggested, replay })));
        });
    }

    /// A start's task read: its match started on it, its pairs drawn to A and B at random.
    pub(super) fn arena_replay_read(&mut self, read: Replayed) {
        let Replayed { conn, id, pairs: (a, b), suggested, replay } = read;
        let answer = replay.map_err(refused).and_then(|r| {
            // Overlapping clicks each read the same suggestion: the first to get here starts it.
            let both = [a.clone(), b.clone()];
            let started = self.state.matches.values().find(|m| suggest::replays(m, &r.task, &both));
            match started.filter(|_| suggested) {
                Some(m) => Err(refused(format!("The suggested match already started as {}.", m.id))),
                None => self.start_drawn(r, a, b),
            }
        });
        conn.answer(id, answer);
    }

    fn start_drawn(&mut self, replay: Replay, a: Pair, b: Pair) -> Result<Value, ErrorBody> {
        let coin = random::bytes_exact::<1>().map_err(|e| refused(e.to_string()))?;
        let (a, b) = if coin[0] & 1 == 1 { (b, a) } else { (a, b) };
        let step = Step::Start { task: replay.task, a, b, request: replay.request };
        self.apply(&Event::Arena(Box::new(step))).answer.unwrap_or(Ok(Value::Null))
    }

    /// `arena.diff`: a side's changes from the start commit to its captured head, read from the mirror on a thread.
    pub(super) fn arena_diff(
        &self,
        conn: &Arc<Conn>,
        id: u64,
        of: &str,
        side: &str,
    ) -> Option<Result<Value, ErrorBody>> {
        let d = match view::diffed(&self.state, of, side) {
            Ok(d) => d,
            Err(why) => return Some(Err(refused(why))),
        };
        let Some(head) = d.head else { return Some(Ok(json!(DiffAnswer { diff: Vec::new() }))) };
        let (home, conn) = (self.opts.home.clone(), Arc::clone(conn));
        std::thread::spawn(move || {
            let read = mirror::ensure(&home, &d.project).and_then(|m| mirror::file_diffs(&home, &m, &d.start, &head));
            conn.answer(id, read.map(|diff| json!(DiffAnswer { diff })).map_err(|e| refused(e.to_string())));
        });
        None
    }
}
