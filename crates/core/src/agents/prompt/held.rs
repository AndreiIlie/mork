// What a builder's or foreman's session already holds of its prompt (fac-618, fac-620, fac-623): a resumed turn
// sends a fixed section, or the plan, only when its text differs from what the session was last sent.

use std::collections::BTreeMap;

use mork_types::reply::Role;
use mork_types::state::{Agent, Job};

use crate::decide::SessionSeen;
use crate::state::State;

/// A turn's sections as its prompt is written: which it sends, and the texts it stages for its job.
pub(crate) struct Sections<'a> {
    held: Option<&'a BTreeMap<String, String>>,
    on: bool,
    pub(crate) staged: BTreeMap<String, String>,
}

impl<'a> Sections<'a> {
    /// A turn of `a`: a resumed planner's or foreman's skips what its session holds; a new session sends everything.
    pub(crate) fn of(a: &'a Agent, resumed: bool) -> Self {
        let on = matches!(a.role, Role::Builder | Role::Foreman);
        Self { held: (on && resumed).then_some(&a.held), on, staged: BTreeMap::new() }
    }

    /// A builder's or foreman's turn in a session known to hold `held` (fac-626); none, everything sent.
    pub(crate) fn holding(a: &Agent, held: Option<&'a BTreeMap<String, String>>) -> Self {
        let on = matches!(a.role, Role::Builder | Role::Foreman);
        Self { held: held.filter(|_| on), on, staged: BTreeMap::new() }
    }

    /// Whether `text` is sent as the section `name`: unless the session holds it. Staged when sent.
    pub(crate) fn sends(&mut self, name: &str, text: &str) -> bool {
        if self.holds(name) == Some(text) {
            return false;
        }
        self.stage(name, text);
        true
    }

    /// The text the session holds as `name`, when this turn may rely on it.
    pub(crate) fn holds(&self, name: &str) -> Option<&'a str> {
        self.held?.get(name).map(String::as_str)
    }

    pub(crate) fn stage(&mut self, name: &str, text: &str) {
        if self.on {
            self.staged.insert(name.to_owned(), text.to_owned());
        }
    }
}

/// At settlement: a compacted session holds nothing it was sent before; a prompt its model answered is held.
pub(crate) fn seen(a: &mut Agent, job: &Job, s: &SessionSeen) {
    if s.compacted {
        compacted(a);
    } else if s.answered {
        a.needs_specification = false;
        a.held.extend(job.staged.clone());
    }
}

pub(crate) fn compacted(a: &mut Agent) {
    a.ran.compacted = true;
    a.needs_specification = true;
    a.held.clear();
}

/// A cut turn's stream may have missed a compaction: clear held sections so the next turn resends them (fac-629).
pub(crate) fn cut(a: &mut Agent) {
    a.held.clear();
}

/// What a seat's reply wrote itself, a recap, is held by its session.
pub(crate) fn wrote(a: &mut Agent, name: &str, text: &str) {
    a.held.insert(name.to_owned(), text.to_owned());
}

/// Whether a rerun needs the fixed sections again.
pub(super) fn lost(a: &Agent, asked: Option<&Job>) -> bool {
    matches!(a.role, Role::Builder | Role::Foreman) && a.session_started && a.held.is_empty() && asked.is_some()
}

/// The sections a retried turn's prompt sent, as its earlier job staged them.
pub(crate) fn retried(state: &State, a: &Agent, prompt: &str) -> BTreeMap<String, String> {
    let ran = state
        .jobs
        .values()
        .filter(|j| j.owner == a.key && !j.request_text().is_empty() && prompt.ends_with(j.request_text()));
    ran.max_by_key(|j| j.spec.created_ms).map(|j| j.staged.clone()).unwrap_or_default()
}
