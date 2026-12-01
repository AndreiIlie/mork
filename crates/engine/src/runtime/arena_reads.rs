// The Arena's reads (fac-836): the overview and the no-task start read the replayable tasks on a thread, then decide
// on the loop with the state as it is; one match's detail answers at once; a side's diff is read from the mirror.

use std::sync::Arc;

use mork_core::arena::{suggest, view};
use mork_types::arena::Task;
use mork_types::arena::answer::{ArenaAnswer, DiffAnswer, MatchAnswer};
use mork_types::protocol::{ErrorBody, ErrorCode};
use serde_json::{Value, json};

use super::{Engine, Input};
use crate::git::mirror;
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

    /// The tasks read: the overview answered, or the suggestion started.
    pub(super) fn arena_tasks_read(&mut self, read: Tasks) {
        let Tasks { conn, id, then, tasks } = read;
        let answer = tasks.map_err(refused).and_then(|tasks| match then {
            Then::Overview => Ok(json!(ArenaAnswer { arena: view::overview(&self.state, self.ctx_now(), tasks) })),
            Then::Start => self.start_suggested(&tasks),
        });
        conn.answer(id, answer);
    }

    fn start_suggested(&mut self, tasks: &[Task]) -> Result<Value, ErrorBody> {
        let Some(s) = suggest::suggest(&self.state, self.ctx_now(), tasks) else {
            let why = if tasks.is_empty() {
                "Nothing to suggest yet: no landed card has a rated builder."
            } else {
                "No unreplayed task sits at a step where two models trade places."
            };
            return Err(refused(why));
        };
        let [a, b] = s.pairs;
        self.arena_start_on(&s.task.card, s.task.deliverable, a, b)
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
