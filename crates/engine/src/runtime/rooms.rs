// The PA rooms' commands. They go past `commit_decided`: a room's words raise no revision, publish no view and journal
// nothing, as they may reach no seat and no log.

use mork_core::rooms::{self, Asked};
use mork_core::state::State;
use mork_types::Command;
use mork_types::config::Config;
use mork_types::pa_room::{RoomShow, Write};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::state::Sender;
use serde_json::{Value, json};

use super::Engine;
use crate::clock;
use crate::secrets::Secrets;
use crate::store::{Store, StoreError};

type Answer = Result<Value, ErrorBody>;

impl Engine {
    /// Answers a room's command.
    pub(super) fn room_command(&mut self, cmd: &Command, from: &Sender) -> Answer {
        let masks = self.known_secrets();
        answer(&self.store, &mut self.state, &self.ctx.config, &masks, (from, cmd), clock::now_ms())
    }
}

/// Reads or decides one room's command, its writes saved before it returns. Each caller is judged here again, so none
/// reaches a room past `buzz`.
pub(crate) fn answer(
    store: &Store,
    state: &mut State,
    config: &Config,
    masks: &Secrets,
    (from, cmd): (&Sender, &Command),
    now: i64,
) -> Answer {
    if let Some(e) = rooms::buzz(state, from, cmd) {
        return Err(e);
    }
    if let Command::RoomList {} = cmd {
        return Ok(rooms::list(state, from));
    }
    if let Command::RoomShow(a) = cmd {
        return show(store, state, from, a);
    }
    // Hashed as it was sent, so a repeat matches even when what it says was masked or a mask has changed since.
    let hash = crate::files::sha256_hex(json!(cmd).to_string().as_bytes());
    let masked = if *from == Sender::Operator { cmd.clone() } else { masked(cmd, masks)? };
    let room = rooms::room_of(&masked).unwrap_or_default();
    let asked = Asked { state, config, from, cmd: &masked, hash: &hash, now };
    let ruled = store.room_command(room, &rooms::wanted(&masked), |records| rooms::decide(asked, records));
    let ruling = ruled.map_err(unsaved)??;
    for w in ruling.writes {
        if let Write::Room(r, _) = w {
            state.rooms.insert(r.id.clone(), r);
        }
    }
    Ok(ruling.answer)
}

// The words of what failed may hold a record's, so the sender alone hears them.
fn unsaved(e: StoreError) -> ErrorBody {
    ErrorBody::new(ErrorCode::Recovering, format!("the room couldn't be read or saved, so send the same again: {e}"))
}

fn masked(cmd: &Command, masks: &Secrets) -> Result<Command, ErrorBody> {
    serde_json::from_value(masks.mask_value(&json!(cmd)))
        .map_err(|_| ErrorBody::new(ErrorCode::Leak, "a known secret stands where the command takes no text"))
}

fn show(store: &Store, state: &State, from: &Sender, a: &RoomShow) -> Answer {
    let mut room = json!(rooms::known(state, &a.room)?);
    if *from == Sender::Operator {
        room["reading"] = json!(store.room_reading(&a.room).map_err(unsaved)?);
    }
    let mut page = store.room_page(a).map_err(unsaved)?.map_err(|why| ErrorBody::new(ErrorCode::Invalid, why))?;
    page["room"] = room;
    Ok(json!({"room.show": page}))
}
