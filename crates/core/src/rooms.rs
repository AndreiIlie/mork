//! The PA rooms: who may send which of their commands, and what each one writes, decided on the records the engine reads
//! for that command alone. A room's conversation and drafts are never in the state, a journal row or a view.

mod drafts;
pub mod entries;
mod points;
mod talk;

use mork_types::config::Config;
use mork_types::pa_room::{
    ENTRY, MAX_RECORD, MAX_TITLE, Records, Room, RoomList, RoomOpen, RoomReference, Wanted, Write,
};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::state::Sender;
use mork_types::{Command, ProjectId};
use serde::Serialize;
use serde_json::{Value, json};

use crate::state::State;

const SEATS: &str = "A PA room is the operator's and its projects' orchestrators': no seat reads or writes one.";
const OPERATOR: &str = "This command of a PA room is the operator's alone.";
const DRAFTS: &str = "A PA room's drafts are the operator's alone.";
const PA: &str = "Taking, answering and ending a PA room's requests is its projects' orchestrators': use `--as orchestrator:<project>`.";
// One wording, so a refusal never tells a room that exists from one that doesn't.
const OUTSIDE: &str = "No PA room with this id covers your project.";

/// A room's command being decided.
#[derive(Clone, Copy)]
pub struct Asked<'a> {
    pub state: &'a State,
    pub config: &'a Config,
    pub from: &'a Sender,
    pub cmd: &'a Command,
    /// The SHA-256 of the command as it was sent, which its repeat has too.
    pub hash: &'a str,
    pub now: i64,
}

/// What a command writes, all at once, before it is answered.
#[derive(Debug, Default)]
pub struct Ruling {
    pub writes: Vec<Write>,
    pub answer: Value,
}

type Ruled = Result<Ruling, ErrorBody>;

impl Ruling {
    fn answer(answer: Value) -> Self {
        Self { writes: Vec::new(), answer }
    }
}

fn refused(words: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, words)
}

fn invalid(words: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Invalid, words)
}

/// The room a command names, empty for the list of them; none for any other command.
pub fn room_of(cmd: &Command) -> Option<&str> {
    if let Command::RoomOpen(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomShow(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomDraft(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomReading(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomSend(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomDecide(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomPoint(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomTake(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomReply(a) = cmd {
        Some(&a.room)
    } else if let Command::RoomEnd(a) = cmd {
        Some(&a.room)
    } else {
        matches!(cmd, Command::RoomList {}).then_some("")
    }
}

/// Whether a room's command is refused for its sender, in words that hold nothing of the room: they are journaled.
pub fn buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let room = room_of(cmd)?;
    let pa = matches!(cmd, Command::RoomTake(_) | Command::RoomReply(_) | Command::RoomEnd(_));
    let words = match from {
        Sender::Operator if pa => PA,
        Sender::Operator => return None,
        Sender::Orchestrator(project) => {
            let shared = pa || matches!(cmd, Command::RoomList {} | Command::RoomShow(_) | Command::RoomPoint(_));
            let covers = |r: &Room| r.projects.contains(project);
            if !shared {
                OPERATOR
            } else if matches!(cmd, Command::RoomShow(a) if a.list == Some(RoomList::Drafts)) {
                DRAFTS
            } else if room.is_empty() && matches!(cmd, Command::RoomList {})
                || state.rooms.get(room).is_some_and(covers)
            {
                return None;
            } else {
                OUTSIDE
            }
        }
        Sender::Agent(_) | Sender::Engine | Sender::Pa => SEATS,
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

/// The rooms the sender reaches.
pub fn list(state: &State, from: &Sender) -> Value {
    let reached = |r: &&Room| match from {
        Sender::Operator => true,
        Sender::Orchestrator(p) => r.projects.contains(p),
        Sender::Agent(_) | Sender::Engine | Sender::Pa => false,
    };
    json!({"room.list": {"rooms": state.rooms.values().filter(reached).collect::<Vec<_>>()}})
}

/// The records deciding a command reads.
pub fn wanted(cmd: &Command) -> Wanted {
    let mut w = Wanted::default();
    if let Command::RoomDraft(a) = cmd {
        w.points.extend(a.point.clone());
        w.drafts.insert(drafts::slot(a.point.as_ref()));
    } else if let Command::RoomReading(a) = cmd {
        w.messages.insert(a.message.clone());
    } else if let Command::RoomSend(a) = cmd {
        w.messages.insert(a.message.clone());
        w.entries.insert(a.message.clone());
        w.requests.insert(a.message.clone());
        w.points.extend(a.point.clone());
        w.drafts.insert(drafts::slot(a.point.as_ref()));
    } else if let Command::RoomDecide(a) = cmd {
        w.decisions.insert(a.decision.clone());
        w.points.extend(a.point.clone());
        w.messages.extend(a.message.clone());
    } else if let Command::RoomPoint(a) = cmd {
        w.points.insert(a.point.clone());
    } else if let Command::RoomTake(a) = cmd {
        w.requests.insert(a.request.clone());
        w.messages.insert(a.request.clone());
        w.unknown = true;
    } else if let Command::RoomReply(a) = cmd {
        w.messages.insert(a.message.clone());
        w.entries.insert(a.message.clone());
        w.requests.extend(a.requests.iter().cloned());
        w.entries.extend(a.entries.iter().cloned());
    } else if let Command::RoomEnd(a) = cmd {
        w.requests.extend(a.requests.iter().cloned());
    }
    w
}

/// Decides a command that writes and that [`buzz`] let through, on the records [`wanted`] named.
pub fn decide(asked: Asked<'_>, records: &Records) -> Ruled {
    if let Command::RoomOpen(a) = asked.cmd {
        return open(asked, a);
    }
    let id = room_of(asked.cmd).unwrap_or_default();
    let room = known(asked.state, id)?;
    if let Command::RoomDraft(a) = asked.cmd {
        drafts::save(a, records)
    } else if let Command::RoomReading(a) = asked.cmd {
        drafts::reading(a, records)
    } else if let Command::RoomSend(a) = asked.cmd {
        talk::send(asked, room, a, records)
    } else if let Command::RoomDecide(a) = asked.cmd {
        points::decide(asked, room, a, records)
    } else if let Command::RoomPoint(a) = asked.cmd {
        points::open(asked, room, a, records)
    } else if let Command::RoomTake(a) = asked.cmd {
        talk::take(asked, a, records)
    } else if let Command::RoomReply(a) = asked.cmd {
        talk::reply(asked, a, records)
    } else if let Command::RoomEnd(a) = asked.cmd {
        talk::end(asked, a, records)
    } else {
        Err(refused(format!("`{}` isn't decided here", asked.cmd.name())))
    }
}

/// The room with this id, for the operator and an orchestrator it covers alike.
pub fn known<'a>(state: &'a State, id: &str) -> Result<&'a Room, ErrorBody> {
    state.rooms.get(id).ok_or_else(|| refused(format!("no PA room `{id}`")))
}

fn open(asked: Asked<'_>, a: &RoomOpen) -> Ruled {
    check_id(&a.room, "room")?;
    let title = a.title.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(invalid(format!("a room's title has 1 to {MAX_TITLE} characters")));
    }
    if a.projects.is_empty() {
        return Err(invalid("a room covers at least one project"));
    }
    if let Some(p) = a.projects.iter().find(|p| !asked.config.projects.contains_key(*p)) {
        return Err(refused(format!("no project `{p}`")));
    }
    let mut projects = a.projects.clone();
    projects.sort();
    projects.dedup();
    let room = Room { id: a.room.clone(), title: title.to_owned(), projects };
    let created = !asked.state.rooms.contains_key(&a.room);
    let answer = json!({"room.open": {"room": room, "created": created}});
    let same = asked.state.rooms.get(&a.room) == Some(&room);
    let writes = if same { Vec::new() } else { vec![Write::Room(room, asked.now)] };
    Ok(Ruling { writes, answer })
}

fn check_id(id: &str, what: &str) -> Result<(), ErrorBody> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if id.is_empty() || id.len() > 64 || !id.chars().all(plain) || id.starts_with(ENTRY) {
        return Err(invalid(format!(
            "a {what}'s id is 1 to 64 letters, digits, dots, hyphens or underscores, and never starts with `{ENTRY}`"
        )));
    }
    Ok(())
}

// A repeat of the command that made a record is answered from it; the same id for anything else is refused.
fn repeats(kept: &str, hash: &str, id: &str) -> Result<(), ErrorBody> {
    if kept == hash {
        return Ok(());
    }
    Err(invalid(format!("`{id}` was already used for something else: nothing was saved; give a new message a new id")))
}

fn covered(room: &Room, project: Option<&ProjectId>) -> Result<(), ErrorBody> {
    match project.filter(|p| !room.projects.contains(p)) {
        Some(p) => Err(refused(format!("this room doesn't cover `{p}`"))),
        None => Ok(()),
    }
}

fn all_covered(room: &Room, references: &[RoomReference]) -> Result<(), ErrorBody> {
    references.iter().try_for_each(|r| covered(room, Some(&r.project)))
}

fn worded(text: &str, what: &str) -> Result<(), ErrorBody> {
    if text.trim().is_empty() { Err(invalid(format!("{what} needs words"))) } else { Ok(()) }
}

fn fits<T: Serialize>(record: &T) -> Result<(), ErrorBody> {
    let size = serde_json::to_vec(record).map_or(usize::MAX, |v| v.len());
    if size <= MAX_RECORD {
        return Ok(());
    }
    Err(ErrorBody::new(
        ErrorCode::TooLarge,
        format!("it takes {size} bytes, over a room's {MAX_RECORD}: nothing was saved"),
    ))
}
