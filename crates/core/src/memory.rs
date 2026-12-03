//! The agents' memories (fac-159), managed through `mork ctl`, and the
//! projects' notes (fac-287), each with the card and seat it came from, apart from the board's own notes.

mod handoffs;
mod lessons;
mod notes;
mod search;
mod similar;
mod staged;

use mork_types::state::Sender;
use mork_types::{Command, ProjectId};

use crate::decide::{Ctx, Decision};
use crate::state::State;
use lessons::{Written, found, known};

pub(crate) use handoffs::handed_off;
pub use handoffs::{HANDOFF, handoff_dir};
pub(crate) use lessons::reviewed;
pub use lessons::view;
pub use notes::view as notes_view;
pub(crate) use notes::{origin, put, under};
pub(crate) use search::index;
pub(crate) use staged::commit;

pub(crate) fn seat_card<'a>(state: &'a State, key: &mork_types::AgentKey) -> Option<&'a mork_types::card::Card> {
    let agent = state.agents.get(key)?;
    let id = crate::messages::places::card_of(state, &agent.place)?;
    state.cards.get(&id)
}

pub(crate) fn dream_foreman<'a>(state: &'a State, from: &Sender) -> Option<&'a mork_types::card::Card> {
    let Sender::Agent(key) = from else { return None };
    let agent = state.agents.get(key)?;
    let card = state.cards.get(agent.place.as_str())?;
    (agent.role == mork_types::reply::Role::Foreman
        && card.stage == mork_types::card::Stage::Report
        && card.lookback.as_ref().is_some_and(|r| r.read == mork_types::lookback::Read::Dream))
    .then_some(card)
}

pub(crate) fn lesson_note_help(mork: Option<&ProjectId>) -> String {
    match mork {
        Some(mork) => format!(
            "File a lesson about your card's project with `mork ctl notes.add lesson '<text>'`. File lessons about Mork or intended for `general` with `mork ctl notes.add lesson --project {mork} '<text>'`. The receiving orchestrator triages the note."
        ),
        None => "File a lesson about your card's project with `mork ctl notes.add lesson '<text>'`. The receiving orchestrator triages the note.".into(),
    }
}

/// One of the memory commands, or the projects' notes'.
pub fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    if matches!(cmd, Command::NotesAdd { .. } | Command::Notes { .. } | Command::NotesDelete { .. }) {
        return notes::command(state, from, cmd, ctx);
    }
    let decided = if let Command::MemoryRead { memory, name } = cmd {
        found(state, memory, name, ctx).map(|f| lessons::read(state, from, f, ctx.now))
    } else if let Command::MemorySearch { words, full } = cmd {
        Ok(Decision::ok(search::search(state, from, words, full.unwrap_or(false))))
    } else if let Command::MemoryWrite { memory, name, description, text, new } = cmd {
        lessons::write(state, from, Written { memory, name, description, text, new: new.unwrap_or(false) }, ctx)
    } else if let Command::MemoryDelete { memory, name } = cmd {
        staged::change(state, from, memory, mork_types::memory::Edit { name: name.clone(), after: None }, false, ctx)
    } else if let Command::MemoryStats { memory, full } = cmd {
        memory
            .as_deref()
            .map_or(Ok(()), |m| known(m, ctx))
            .map(|()| Decision::ok(lessons::stats(state, memory.as_deref(), ctx.config, full.unwrap_or(false))))
    } else {
        Err(format!("`{}` isn't a memory command", cmd.name()))
    };
    decided.unwrap_or_else(Decision::refused)
}
