// A review as the window and the overview show it (fac-674, fac-680).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::CardId;

/// Where a raised review finding stands: a drop outranks a decline, which outranks a plain resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingState {
    Open,
    Resolved,
    Declined,
    Dropped,
}

/// One raised review finding as an overview round carries it, with its proof (fac-674, fac-698).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingView {
    pub n: u32,
    pub round: u32,
    pub by: String,
    pub file: String,
    pub line: i64,
    pub summary: String,
    pub state: FindingState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proof: String,
}

/// A folded internal review card's seats and current round for its parent card's room (fac-680).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldedReview {
    pub card: CardId,
    pub round: u32,
    /// Its foreman, the parent of its reviewers, with its own state (fac-696).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreman: Option<crate::view::AgentRow>,
    /// Its reviewers, as spawned.
    pub reviewers: Vec<crate::view::AgentRow>,
    /// Its other seats, its foreman's DM among them: no reviewer, nor its foreman (fac-696).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<crate::view::AgentRow>,
}

/// One review round under the current plan, with the findings its verdict named (fac-680).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundView {
    pub n: u32,
    pub commit: String,
    pub verdict: String,
    #[serde(default)]
    pub findings: Vec<FindingView>,
    /// Counts for seats with a recorded reviewer verdict in this round.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewers: BTreeMap<String, ReviewerCounts>,
}

/// One reviewer's reported findings and those credited to it by the round's verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerCounts {
    pub reported: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<usize>,
}

/// One finding in an open triage ask inside the Card Room, with its proof (fac-680).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageFindingView {
    pub n: u32,
    pub by: String,
    pub file: String,
    pub line: i64,
    pub summary: String,
    pub proof: String,
}

/// Open failed-round triage data attached to the card's room view (fac-680, fac-694).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageView {
    pub ask: crate::AskId,
    pub review: CardId,
    pub round: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stalemate: bool,
    pub findings: Vec<TriageFindingView>,
}
