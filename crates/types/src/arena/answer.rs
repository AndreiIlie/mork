//! What the Arena's reads answer (fac-836): a match's sides only once both sides' results are in, and who each was,
//! what it cost and how long it took only once the verdict is given.

use serde::{Deserialize, Serialize};

use super::{Checks, End, Judge, Moved, Pair, Status, Suite, Task, Vote};
use crate::CardId;
use crate::choice::{Rating, Topic};
use crate::config::Effort;
use crate::view::ModelChoice;

/// `arena`'s answer with no match named.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArenaAnswer {
    pub arena: ArenaView,
}

/// The Arena: its suggestion, its matches, this install's scores, the replayable tasks and what the pickers offer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArenaView {
    /// The suggested match's topic and step alone; none when nothing can be suggested.
    pub suggestion: Option<Suggested>,
    /// Every match, newest first.
    pub matches: Vec<MatchRow>,
    /// Each builder topic's scored pairs, highest Elo first.
    pub scores: Vec<TopicScores>,
    /// Every replayable task, newest landed first.
    pub tasks: Vec<Task>,
    /// The catalog's models, for the pickers.
    pub choices: Vec<ModelChoice>,
    pub efforts: Vec<Effort>,
}

/// What the suggestion shows: its task's topic and step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggested {
    pub topic: Topic,
    pub step: u8,
}

/// A match in the Arena's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchRow {
    pub id: String,
    pub card: CardId,
    /// Its deliverable's name.
    pub name: String,
    pub topic: Topic,
    pub rating: Rating,
    pub status: Status,
    /// How many sides have submitted, never which.
    pub submitted: u8,
    pub started_ms: i64,
    /// The operator's verdict, once given.
    pub verdict: Option<Vote>,
}

/// A builder topic's scored pairs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicScores {
    pub topic: Topic,
    pub rows: Vec<ScoreView>,
}

/// A pair's score as the engine's choice reads it, beside the Elo Mork shipped it with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreView {
    pub pair: Pair,
    /// Its model's maker: `anthropic`, `openai` or `google`; none for another.
    pub vendor: Option<String>,
    pub elo: f64,
    /// The Elo Mork shipped it with; none for an own row no shipped row scores any more.
    pub shipped: Option<f64>,
    /// API dollars per task.
    pub price: f64,
    pub matches: u32,
}

/// `arena`'s answer for one match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchAnswer {
    #[serde(rename = "match")]
    pub of: MatchView,
}

/// One match as the operator may see it now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchView {
    pub id: String,
    pub task: Task,
    pub status: Status,
    pub submitted: u8,
    pub started_ms: i64,
    /// Each side once both sides' results are in, even after a cancel; none before.
    pub a: Option<SideView>,
    pub b: Option<SideView>,
    pub judges: Vec<Judge>,
    pub verdict: Option<VerdictView>,
    pub cancelled_ms: Option<i64>,
}

/// What a side submitted and what its checks and suite found; who it was only after the verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SideView {
    pub end: End,
    /// Whether it committed anything; neither checks nor suite run when it didn't.
    pub committed: bool,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    pub checks: Option<Checks>,
    pub suite: Option<Suite>,
    pub revealed: Option<Reveal>,
}

/// Who a side was, what its turns cost and took, and what the verdict moved for its pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reveal {
    pub pair: Pair,
    /// Its turns' API dollars in millionths, as far as they were reported.
    pub cost_micros: u64,
    /// Some turn's cost went unreported.
    pub cost_unknown: bool,
    pub ms: u64,
    pub moved: Moved,
}

/// The operator's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictView {
    pub vote: Vote,
    pub at_ms: i64,
}

/// `arena.diff`'s answer: a side's changes from the start commit to its head, file by file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffAnswer {
    pub diff: Vec<FileDiff>,
}

/// One file's change: its mode change, then its hunks from the first header, or git's binary line; with neither, git's
/// own lines for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    pub patch: String,
}
