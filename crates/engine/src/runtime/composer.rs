// A line typed in the web composer, read with the state at hand: a card it names is one the state knows.

use std::collections::BTreeSet;

use mork_core::state::State;
use mork_types::Command;
use mork_types::catalog::{CATALOG, slash_fields};
use mork_types::input::{self, Parsed};
use mork_types::protocol::{ComposerAction, ComposerRequest, ErrorBody, ErrorCode, Request};
use serde_json::{Value, json};

pub(super) enum Composed {
    /// A command, to run as any other request of the connection's.
    Command(Request),
    /// What the window does itself, or why nothing is sent.
    Answer(Result<Value, ErrorBody>),
}

pub(super) fn read(state: &State, req: ComposerRequest) -> Composed {
    let draft = req.composer;
    let refuse = |code, message: String| Composed::Answer(Err(ErrorBody::new(code, message)));
    let cards = |word: &str| spelled(state, word);
    let parsed = input::submission(&draft.text, &draft.images, &draft.context, draft.now, &cards)
        .unwrap_or_else(|note| Parsed::Note(note.into()));
    let action = match parsed {
        Parsed::Send(Command::Watch { .. }) => {
            return refuse(ErrorCode::Refused, "Use `mork ctl watch` in a terminal to watch a place.".into());
        }
        Parsed::Send(cmd) => {
            return Composed::Command(Request { id: req.id, cmd: json!(whole(cmd)), sent_as: None });
        }
        Parsed::Open(card) => {
            if let Some(note) = input::open_refusal(&card) {
                return refuse(ErrorCode::Invalid, note);
            }
            ComposerAction::Open { card }
        }
        Parsed::Help => ComposerAction::Help { commands: help() },
        Parsed::Usage(_) => ComposerAction::Usage,
        Parsed::Note(message) => return refuse(ErrorCode::Invalid, message),
        Parsed::Nothing => return Composed::Answer(Ok(json!({}))),
    };
    Composed::Answer(Ok(json!({"composer": action})))
}

// The known cards with this ID in any case, each once: a run and its board card share one.
fn spelled(state: &State, word: &str) -> Vec<String> {
    let known = state.board.keys().chain(state.cards.keys()).chain(state.unloaded.cards.keys());
    let same: BTreeSet<&str> = known.map(|id| id.as_str()).filter(|id| id.eq_ignore_ascii_case(word)).collect();
    same.into_iter().map(str::to_owned).collect()
}

// The window merges a typed history's page into its view, which draws whole messages (fac-897).
fn whole(cmd: Command) -> Command {
    match cmd {
        Command::History { place, before, count, turns, .. } => {
            Command::History { place, before, count, turns, full: Some(true) }
        }
        other => other,
    }
}

fn help() -> Vec<(String, String)> {
    let mut commands: Vec<_> = CATALOG
        .iter()
        .filter(|spec| !matches!(spec.name, "usage" | "watch"))
        .map(|spec| (format!("/{}", spec.name), slash_fields(spec)))
        .collect();
    commands.sort_unstable();
    commands
}
