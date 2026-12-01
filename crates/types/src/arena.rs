//! The Arena (fac-836): blind replay matches of a landed builder deliverable on two pairs, the operator's verdict,
//! and this install's own score rows laid over the shipped table.

pub mod answer;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::choice::{Key, Rating, Topic};
use crate::config::{Cli, Effort};
use crate::{CardId, ProjectId};

/// The seat whose deliverables are replayed and whose scores a verdict moves.
pub const SEAT: &str = "builder";

/// A CLI, model and effort: what a side or a judge runs on.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Pair {
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
}

impl Pair {
    /// Reads `<cli> <model> <effort>`, as `arena.start --pairs` names each pair.
    pub fn parse(words: &str) -> Result<Self, String> {
        let bad = || format!("`{words}` isn't a pair: write its CLI, model and effort, as `codex gpt-6.2-sol xhigh`");
        let mut parts = words.split_whitespace();
        let (Some(cli), Some(model), Some(effort), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        Self::of(cli, model, effort).ok_or_else(bad)
    }

    // The pair of a CLI, a model and an effort as words, if the CLI and effort are known.
    fn of(cli: &str, model: &str, effort: &str) -> Option<Self> {
        Some(Self { cli: Cli::parse(cli)?, model: model.to_owned(), effort: Effort::parse(effort)? })
    }

    /// Its key in the score table for a builder topic.
    pub fn key(&self, topic: Topic) -> Key {
        Key { seat: SEAT.to_owned(), topic: Some(topic), cli: self.cli, model: self.model.clone(), effort: self.effort }
    }
}

impl fmt::Display for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.cli.as_str(), self.model, self.effort.as_str())
    }
}

/// A side of a match, drawn at random at its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideName {
    A,
    B,
}

impl SideName {
    pub const BOTH: [Self; 2] = [Self::A, Self::B];

    pub fn parse(word: &str) -> Option<Self> {
        Self::BOTH.into_iter().find(|s| s.as_str() == word)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
        }
    }
}

/// The first segment of every Arena seat's key and place, and of its match's folder under Mork's home: no card id.
pub const SEATS: &str = "arena";

/// An Arena seat: one side of a match, or its `n`th judge, from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    Side(SideName),
    Judge(usize),
}

/// An Arena seat's key, also its place: `arena/<match>/<a|b>` or `arena/<match>/judge-<n>`.
pub fn seat_key(id: &str, seat: Seat) -> String {
    match seat {
        Seat::Side(s) => format!("{SEATS}/{id}/{}", s.as_str()),
        Seat::Judge(n) => format!("{SEATS}/{id}/judge-{n}"),
    }
}

/// The mirror's ref holding a side's captured head: `refs/arena/<match>/<a|b>`.
pub fn head_ref(id: &str, side: SideName) -> String {
    format!("refs/arena/{id}/{}", side.as_str())
}

/// The match and seat a key names, if it is an Arena seat's.
pub fn seat_of(key: &str) -> Option<(&str, Seat)> {
    let mut parts = key.split('/');
    let (Some(SEATS), Some(id), Some(seat), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    Match::number(id)?;
    let seat = match seat.strip_prefix("judge-") {
        Some(n) => Seat::Judge(n.parse().ok().filter(|n| *n > 0)?),
        None => Seat::Side(SideName::parse(seat)?),
    };
    Some((id, seat))
}

/// Whether an agent key, a place or a job's owner is the Arena's: a match's seat, its place, or a side's work. No
/// general read shows one, so nothing tells side A's pair, cost or time from side B's.
pub fn of_arena(key: &str) -> bool {
    key.split_once('/').is_some_and(|(head, _)| head == SEATS)
}

/// A landed full card's builder deliverable, replayed from the commit its build started at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub project: ProjectId,
    pub card: CardId,
    pub title: String,
    /// The deliverable's number on its card, from 1.
    pub deliverable: u64,
    pub name: String,
    /// Its builder's deciding topic.
    pub topic: Topic,
    /// Its builder's rating for that topic.
    pub rating: Rating,
    /// The commit both sides build from.
    pub start: String,
    pub landed_ms: i64,
    /// Its tasks' titles, in order.
    pub tasks: Vec<String>,
}

/// How a side's first ended turn ended: its outcome, or a turn that failed after its retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Built,
    Blocked,
    Failed,
}

/// What a side's first ended turn submitted: its committed head alone, and what its turns cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submission {
    pub end: End,
    /// Its committed head; none when it committed nothing.
    pub head: Option<String>,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    /// Its turns' API dollars, in millionths, as far as they were reported.
    pub cost_micros: u64,
    /// Some turn's cost went unreported, so `cost_micros` falls short of the whole.
    pub cost_unknown: bool,
    /// Its turns' run time.
    pub ms: u64,
}

impl Submission {
    /// Its cost in dollars when it ended `built` with every turn's cost known: the one a verdict blends.
    pub fn blendable(&self) -> Option<f64> {
        // why: millionths of a dollar stay far below f64's exact integer range.
        #[allow(clippy::cast_precision_loss)]
        let dollars = self.cost_micros as f64 / 1e6;
        (self.end == End::Built && !self.cost_unknown).then_some(dollars)
    }
}

/// A checks finding: where it is, then what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckFinding {
    pub at: String,
    pub words: String,
}

/// A side's checks on its head: passed, or failed with their findings; or why they couldn't run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "run", rename_all = "lowercase")]
pub enum Checks {
    Ran { passed: bool, findings: Vec<CheckFinding> },
    Unrun { why: String },
}

/// A side's suite on its head: its failed tests as plain rows, its last lines when it failed naming none, and its
/// count when the runner gave one; or why it couldn't run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "run", rename_all = "lowercase")]
pub enum Suite {
    Ran {
        passed: bool,
        failures: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tail: Vec<String>,
        tests: Option<u64>,
    },
    Unrun {
        why: String,
    },
}

/// One side of a match: its pair, fixed for the match, what it submitted, then its checks and suite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Side {
    pub pair: Pair,
    /// Its pair's score when the match started: what the verdict moves if no row scores the pair by then.
    pub start: Standing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission: Option<Submission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Checks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<Suite>,
    /// Its next run, waiting for a test slot: a card's waiting run goes first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<crate::work::ArenaWork>,
    /// Its last job was cut and runs once more: a second cut in a row means it couldn't run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl Side {
    /// A side about to build on `pair`, scored `start` as the match starts.
    pub fn new(pair: Pair, start: Standing) -> Self {
        Self { pair, start, submission: None, checks: None, suite: None, waiting: None, cut: false }
    }

    /// Whether its checks and suite have both ended; at its submission when it committed nothing, as neither runs.
    pub fn results_in(&self) -> bool {
        match &self.submission {
            None => false,
            Some(s) if s.head.is_none() => true,
            Some(_) => self.checks.is_some() && self.suite.is_some(),
        }
    }
}

/// A judge's vote, or the operator's verdict: a side, or a tie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vote {
    A,
    B,
    Tie,
}

impl Vote {
    /// Reads `a`, `b` or `tie`.
    pub fn parse(word: &str) -> Option<Self> {
        [Self::A, Self::B, Self::Tie].into_iter().find(|v| v.as_str() == word)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
            Self::Tie => "tie",
        }
    }

    /// What it scores a side: 1 for a win, a half for a tie, 0 for a loss.
    pub fn score(self, side: SideName) -> f64 {
        match (self, side) {
            (Self::Tie, _) => 0.5,
            (Self::A, SideName::A) | (Self::B, SideName::B) => 1.0,
            (Self::A | Self::B, _) => 0.0,
        }
    }
}

/// Where a judge stands: judging, its vote with its reason, failed, or stopped by the match's end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Judging {
    Judging,
    Voted { vote: Vote, reason: String },
    Failed { why: String },
    Stopped,
}

/// A judge the operator invited: advice only, on the pair he named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Judge {
    pub pair: Pair,
    pub invited_ms: i64,
    pub state: Judging,
}

/// A pair's score as a verdict read or left it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub elo: f64,
    pub price: f64,
    pub matches: u32,
}

/// What a verdict moved for one side: its pair's score before and after, and whether its cost blended in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub before: Standing,
    pub after: Standing,
    pub blended: bool,
}

/// The operator's verdict, and what it moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub vote: Vote,
    pub at_ms: i64,
    pub a: Moved,
    pub b: Moved,
}

/// Where a match stands, read from its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Fewer than both sides have submitted.
    Building,
    /// Both submitted; some side's checks or suite still runs.
    Checking,
    /// Every result is in: judges may be invited and the verdict given.
    ToJudge,
    Judged,
    Cancelled,
}

/// One task replayed by two sides (entity kind `match`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Match {
    /// `match-<n>`.
    pub id: String,
    pub task: Task,
    pub started_ms: i64,
    pub a: Side,
    pub b: Side,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judges: Vec<Judge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled_ms: Option<i64>,
}

impl Match {
    /// The id of the `n`th match.
    pub fn id_of(n: u64) -> String {
        format!("match-{n}")
    }

    /// The number of a match's id.
    pub fn number(id: &str) -> Option<u64> {
        id.strip_prefix("match-")?.parse().ok()
    }

    pub fn side(&self, s: SideName) -> &Side {
        match s {
            SideName::A => &self.a,
            SideName::B => &self.b,
        }
    }

    pub fn side_mut(&mut self, s: SideName) -> &mut Side {
        match s {
            SideName::A => &mut self.a,
            SideName::B => &mut self.b,
        }
    }

    /// How many sides have submitted.
    pub fn submitted(&self) -> usize {
        SideName::BOTH.into_iter().filter(|s| self.side(*s).submission.is_some()).count()
    }

    pub fn status(&self) -> Status {
        if self.cancelled_ms.is_some() {
            Status::Cancelled
        } else if self.verdict.is_some() {
            Status::Judged
        } else if self.submitted() < 2 {
            Status::Building
        } else if !(self.a.results_in() && self.b.results_in()) {
            Status::Checking
        } else {
            Status::ToJudge
        }
    }
}

/// This install's own score row for a pair (entity kind `score`): made at its first verdict from the score it had,
/// and never overwritten by a release; it still scores the pair once a release drops its shipped row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub seat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<Topic>,
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
    pub elo: f64,
    pub price: f64,
    pub matches: u32,
}

impl Score {
    /// The row for `key` at `standing`.
    pub fn of(key: &Key, standing: Standing) -> Self {
        Self {
            seat: key.seat.clone(),
            topic: key.topic,
            cli: key.cli,
            model: key.model.clone(),
            effort: key.effort,
            elo: standing.elo,
            price: standing.price,
            matches: standing.matches,
        }
    }

    pub fn key(&self) -> Key {
        Key {
            seat: self.seat.clone(),
            topic: self.topic,
            cli: self.cli,
            model: self.model.clone(),
            effort: self.effort,
        }
    }

    /// Its id in the store: its seat key and its pair, as `builder.ui codex gpt-6.2-sol xhigh`.
    pub fn id(&self) -> String {
        let seat = self.topic.map_or_else(|| self.seat.clone(), |t| format!("{}.{}", self.seat, t.as_str()));
        format!("{seat} {} {} {}", self.cli.as_str(), self.model, self.effort.as_str())
    }
}
