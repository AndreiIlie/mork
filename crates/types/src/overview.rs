//! Per-card Overview stage spine carried on the card room's `PlaceView` (fac-684).

use serde::{Deserialize, Serialize};

/// Structured kind of an Overview stage row (fac-698).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewStageKind {
    Spec,
    Build,
    Verify,
    Land,
    Report,
    Review,
    /// One deliverable of a full card's outline, standing in for its Build (fac-859).
    Deliverable,
    /// Builder fixing checks, suite, or review findings between verify rounds (fac-884).
    Fix,
}

/// Where a stage milestone stands in the Overview spine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverviewStageAt {
    Passed,
    Failed,
    BaseMoved,
    Current,
    /// A deliverable not started yet: its window is unknown and its start is 0.
    ToCome,
}

/// One milestone in the card's Overview spine: its kind, state, window, summary, and round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewStage {
    pub kind: OverviewStageKind,
    pub label: String,
    pub at: OverviewStageAt,
    pub start_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// A round stage's verdict, commit, and named findings with proofs (fac-698).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<crate::review::RoundView>,
    /// A deliverable stage's number, phase and builder session pick (fac-859).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliverable: Option<OverviewDeliverable>,
    /// The seats the card spawned in this stage's window, live or ended: a full card's Specs and deliverables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<crate::AgentKey>,
}

/// A deliverable stage's own facts: one deliverable is one builder session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewDeliverable {
    /// Its number in the outline, from 1.
    pub n: u32,
    /// `plan` while its plan is agreed, `build` once approved; absent before it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The finished session's pick, from its `deliverable.completed` row; the live one's is its seat's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<SessionPick>,
}

/// The model, effort and difficulty a builder session ran at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPick {
    /// The model's display label (`Opus 5.5`).
    pub label: String,
    pub effort: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<crate::choice::Difficulty>,
}

/// Per-card Overview stream of stages in run order, built in `core` for the web Card Room.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewView {
    pub stages: Vec<OverviewStage>,
    /// The current stage's live rows (fac-691).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live: Vec<LiveRow>,
}

/// One live row under the current stage (fac-691): a verification step or a working seat, its words and its time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveRow {
    /// `Checks`, `Suite`, `Review R<n>`, or a seat's name.
    pub name: String,
    /// A reviewer's topic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub words: String,
    /// It runs now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// A reviewer under its round's row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub under: bool,
    /// It names a seat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seat: bool,
    /// When it started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<i64>,
    /// The running suite's counts so far, when its output gives them (fac-697).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<SuiteProgress>,
}

/// What a running suite's output has counted so far (fac-697): tests, or a Jest suite's test files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuiteProgress {
    pub passed: u32,
    pub failed: u32,
    /// How many it runs in all, when its runner said so up front.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    /// It counts test files rather than tests.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
    /// The test, or file, that ended last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
}
