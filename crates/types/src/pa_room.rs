//! A PA room: one conversation with a project's outside orchestrator session, kept apart from the cards' places. Its
//! commands' fields, the records the store keeps of it, and what one command reads and writes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::state::Sender;
use crate::{AskId, CardId, PlaceId, ProjectId};

/// The most bytes one message, draft, point, decision or reply takes as stored.
pub const MAX_RECORD: usize = 256 << 10;

/// The longest title of a room, in characters.
pub const MAX_TITLE: usize = 200;

/// The prefix of the ids the engine gives a room's entries, which no client's id has.
pub const ENTRY: &str = "entry-";

/// The whole of a message's height, as a reading position's offset counts it.
pub const WHOLE: u64 = 1000;

/// Words quoted from a message of the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomQuote {
    pub message: String,
    pub text: String,
}

/// A card, or one finding of it, under its own project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomReference {
    pub project: ProjectId,
    pub card: CardId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<u64>,
}

/// What a point, a decision or an entry came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RoomSource {
    Card {
        card: CardId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finding: Option<u64>,
    },
    Ask {
        ask: AskId,
    },
    Message {
        place: PlaceId,
        seq: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelectionDirection {
    Forward,
    Backward,
    None,
}

/// The selection in a draft, its ends and direction as a browser's text field gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomSelection {
    pub start: u64,
    pub end: u64,
    pub direction: SelectionDirection,
}

/// Creates a room, or changes its title and the projects it covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomOpen {
    pub room: String,
    pub title: String,
    pub projects: Vec<ProjectId>,
}

/// One list of a room, a page at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomShow {
    pub room: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<RoomList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoomList {
    #[default]
    Messages,
    /// The requests saved or handed over, whose outcome nobody reported.
    Requests,
    Points,
    Decisions,
    Entries,
    /// The operator's alone.
    Drafts,
}

/// Saves the main draft, or a point's, over the revision `base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomDraft {
    pub room: String,
    pub base: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<RoomSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<RoomQuote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<RoomReference>,
}

/// Saves the operator's reading position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomReading {
    pub room: String,
    pub message: String,
    /// How far into the message the view starts, in thousandths of the message's height.
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<bool>,
}

/// Saves the operator's message and its request, both under the id `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomSend {
    pub room: String,
    pub message: String,
    pub text: String,
    /// The revision of the draft it sends, cleared only at that revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<RoomQuote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<RoomReference>,
}

/// Records the operator's decision, which settles `point` when it names one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomDecide {
    pub room: String,
    pub decision: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    /// The operator's message it was made in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RoomSource>,
}

/// Opens a talking point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomPoint {
    pub room: String,
    pub point: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RoomSource>,
}

/// Hands one saved request over to the PA, once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomTake {
    pub room: String,
    pub request: String,
}

/// Records the PA's reply to the requests and entries it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomReply {
    pub room: String,
    pub message: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<String>,
}

/// Reports how requests handed over ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomEnd {
    pub room: String,
    pub outcome: RoomOutcome,
    pub requests: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoomOutcome {
    Completed,
    Interrupted,
}

/// What the state holds of a room: never its conversation or a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    pub id: String,
    pub title: String,
    pub projects: Vec<ProjectId>,
}

/// A record under its id, with its place in the room's order and the hash of the command that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept<T> {
    pub id: String,
    pub seq: u64,
    pub hash: String,
    pub data: T,
}

/// A message of the chat. The operator's belongs to its own request, the PA's to those it answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spoken {
    pub from: Sender,
    pub time: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<RoomQuote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<RoomReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    pub requests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<String>,
}

/// What a send did to the draft it named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentDraft {
    pub revision: u64,
    pub cleared: bool,
}

/// Where a request stands. `Handed` says its outcome is unknown, never that nothing runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestState {
    Saved,
    Handed,
    Completed,
    Interrupted,
}

impl RequestState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Handed => "handed",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
        }
    }
}

impl From<RoomOutcome> for RequestState {
    fn from(o: RoomOutcome) -> Self {
        match o {
            RoomOutcome::Completed => Self::Completed,
            RoomOutcome::Interrupted => Self::Interrupted,
        }
    }
}

/// Who moved a request, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    pub by: Sender,
    pub time: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestMoves {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed: Option<Moved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Moved>,
}

/// A request to the PA, under its message's id and number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoomRequest {
    pub id: String,
    pub seq: u64,
    pub project: Option<ProjectId>,
    pub state: RequestState,
    #[serde(flatten)]
    pub moves: RequestMoves,
}

/// What a draft holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unsent {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<RoomSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<RoomQuote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<RoomReference>,
}

/// A draft at its revision, and the message that cleared it, until it is saved again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRow {
    pub revision: u64,
    pub data: Unsent,
    pub cleared_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Raised {
    pub by: Sender,
    pub time: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RoomSource>,
}

/// A talking point, open until a decision settles it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointRow {
    pub kept: Kept<Raised>,
    pub decision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    pub time: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RoomSource>,
}

/// An entry of a room's coordination, which the chat never shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Noted {
    /// Something that happened in a project the room covers, in the engine's own words.
    Event { time: i64, project: ProjectId, source: RoomSource, line: String },
    /// The PA's reply to entries alone.
    Reply { time: i64, from: Sender, text: String, entries: Vec<String> },
}

/// An event for one room, numbered as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomEvent {
    pub room: String,
    pub data: Noted,
}

/// The records one command reads, by id. A draft's is its point's, empty for the main one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    pub messages: BTreeSet<String>,
    pub requests: BTreeSet<String>,
    pub points: BTreeSet<String>,
    pub decisions: BTreeSet<String>,
    pub entries: BTreeSet<String>,
    pub drafts: BTreeSet<String>,
    /// The requests handed over and not reported.
    pub unknown: bool,
}

/// What the store holds of a [`Wanted`], and the next number of each list a command adds to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records {
    pub messages: BTreeMap<String, (Kept<Spoken>, Option<SentDraft>)>,
    pub requests: BTreeMap<String, RoomRequest>,
    pub points: BTreeMap<String, PointRow>,
    pub decisions: BTreeMap<String, Kept<Decided>>,
    pub entries: BTreeMap<String, Kept<Noted>>,
    pub drafts: BTreeMap<String, DraftRow>,
    /// The first of the requests handed over and not reported, and how many there are.
    pub unknown: (Vec<String>, u64),
    pub next: Next,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Next {
    pub message: u64,
    pub point: u64,
    pub decision: u64,
    pub entry: u64,
}

/// One row a command writes, in its room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Room(Room, i64),
    Reading(RoomReading),
    Draft(String, DraftRow),
    Message(Kept<Spoken>, Option<SentDraft>),
    Request(RoomRequest),
    Point(Kept<Raised>),
    Decision(Kept<Decided>),
    /// The point a decision settles, and that decision.
    Settled(String, String),
    Entry(Kept<Noted>),
}
