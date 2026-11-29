use serde::Serialize;

use crate::{config::RoutingMode, routing::Arm};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct QualityGroup {
    pub project: String,
    pub role: String,
    pub model: String,
    pub effort: String,
}

#[derive(Debug, Default, Serialize)]
pub struct FirstPass {
    pub verified: usize,
    pub first_pass: usize,
    pub first_pass_percent: Option<f64>,
    pub landed: usize,
    pub median_rounds: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct Precision {
    pub findings: usize,
    pub fixed: usize,
    pub declined: usize,
    pub covered: usize,
    pub stalled: usize,
    pub fixed_percent: Option<f64>,
    pub declined_percent: Option<f64>,
    pub stalemate_percent: Option<f64>,
}

#[derive(Debug, Default, Serialize)]
pub struct QualitySpend {
    pub cards: usize,
    pub average_dollars: f64,
    pub unknown: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct FailureRate {
    pub turns: usize,
    pub calls: u64,
    pub failed: u64,
    pub percent: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct BuilderRow {
    pub group: QualityGroup,
    pub counts: FirstPass,
}

#[derive(Debug, Serialize)]
pub struct FindingRow {
    pub group: QualityGroup,
    pub lens: String,
    pub counts: Precision,
}

#[derive(Debug, Serialize)]
pub struct SpendRow {
    pub group: QualityGroup,
    pub spend: QualitySpend,
}

#[derive(Debug, Serialize)]
pub struct ToolRow {
    pub group: QualityGroup,
    pub counts: FailureRate,
}

#[derive(Debug, Default, Serialize)]
pub struct Quality {
    pub since_ms: i64,
    pub builders: Vec<BuilderRow>,
    pub findings: Vec<FindingRow>,
    pub spend: Vec<SpendRow>,
    pub tools: Vec<ToolRow>,
}

#[derive(Debug, Serialize)]
pub struct QualityAnswer {
    pub quality: Quality,
    pub leaderboard: QualityLeaderboard,
    pub projects: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct QualityLeaderboard {
    pub foremen: Vec<RankedQuality>,
    pub builders: Vec<RankedQuality>,
    pub reviewers: Vec<ReviewerRanking>,
    pub picks: Vec<QualityPick>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct QualityInterval {
    pub mean: f64,
    pub low: f64,
    pub high: f64,
    pub weight: f64,
}

#[derive(Debug, Serialize)]
pub struct RankedQuality {
    pub arm: Arm,
    pub rate: QualityInterval,
}

#[derive(Debug, Serialize)]
pub struct ReviewerRanking {
    pub lens: Option<String>,
    pub rows: Vec<RankedReviewer>,
}

#[derive(Debug, Serialize)]
pub struct RankedReviewer {
    pub arm: Arm,
    pub catch_rate: QualityInterval,
    pub precision: QualityInterval,
}

#[derive(Debug, Serialize)]
pub struct QualityPick {
    pub seq: i64,
    pub time_ms: i64,
    pub agent: String,
    pub mode: RoutingMode,
    pub pick: Option<Arm>,
    pub launched: Option<Arm>,
}
