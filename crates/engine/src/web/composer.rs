// Local composer actions answer on the WebSocket without reaching the operator socket.

use mork_types::Command;
use mork_types::catalog::{CATALOG, slash_fields};
use mork_types::input::{self, Parsed};
use mork_types::protocol::{ComposerAction, ComposerRequest, ErrorBody, ErrorCode, MAX_LINE};
use serde_json::json;

pub(super) enum Destination {
    Socket(String),
    Browser(String),
}

pub(super) fn route(text: String) -> Destination {
    let Ok(req) = serde_json::from_str::<ComposerRequest>(&text) else { return Destination::Socket(text) };
    let draft = req.composer;
    let id = req.id;
    let refuse = |code, message: String| {
        Destination::Browser(json!({"id": id, "err": ErrorBody::new(code, message)}).to_string())
    };
    let parsed = input::submission(&draft.text, &draft.images, &draft.context, draft.now)
        .unwrap_or_else(|note| Parsed::Note(note.into()));
    let action = match parsed {
        Parsed::Send(Command::Watch { .. }) => {
            return refuse(ErrorCode::Refused, "Use `mork ctl watch` in a terminal to watch a place.".into());
        }
        Parsed::Send(cmd) => {
            let line = json!({"id": id, "cmd": whole(cmd)}).to_string();
            if line.len() > MAX_LINE {
                return refuse(ErrorCode::TooLarge, "the line is over 1 MiB".into());
            }
            return Destination::Socket(line);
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
        Parsed::Nothing => return Destination::Browser(json!({"id": id, "ok": {}}).to_string()),
    };
    Destination::Browser(json!({"id": id, "ok": {"composer": action}}).to_string())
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
        .filter(|spec| !spec.faults_only && !matches!(spec.name, "usage" | "watch"))
        .map(|spec| (format!("/{}", spec.name), slash_fields(spec)))
        .collect();
    commands.sort_unstable();
    commands
}
