use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{Cli, Effort};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandingEvidence {
    pub candidate: crate::Sha,
    pub submitted: crate::Sha,
    pub round: Option<u32>,
}

pub type Axes = BTreeMap<String, serde_json::Number>;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fault {
    #[default]
    None,
    Planner,
    Builder,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixedRun {
    pub card: crate::CardId,
    pub run: u32,
}

pub const NEUTRAL_HARDNESS: f64 = 0.5;

pub fn hardness<'a>(values: impl Iterator<Item = &'a serde_json::Number>) -> f64 {
    values.filter_map(serde_json::Number::as_f64).reduce(f64::max).unwrap_or(NEUTRAL_HARDNESS)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Arm {
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
}

#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct Estimate {
    pub sum: f64,
    pub weight: f64,
}

impl Estimate {
    pub fn add(&mut self, sum: f64, weight: f64) {
        self.sum += sum;
        self.weight += weight;
    }

    pub fn mean(self, fallback: f64) -> f64 {
        if self.weight > 0.0 { self.sum / self.weight } else { fallback }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Levels {
    pub global: Estimate,
    pub leaves: BTreeMap<String, Estimate>,
}

#[derive(Debug, PartialEq)]
pub struct PartnerEffect {
    pub synergy: f64,
    pub weight: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Term {
    pub mean: f64,
    pub sd: f64,
    pub rows: f64,
}

#[derive(Debug, Default, Serialize)]
pub struct Fit {
    pub terms: BTreeMap<String, Term>,
    pub typical_judges: f64,
}

#[derive(Debug, Default)]
pub struct SuiteCounts {
    pub pass: Estimate,
    pub given_clean: Estimate,
}

#[derive(Debug, Default)]
pub struct Statistics {
    pub fits: BTreeMap<String, Fit>,
    pub suites: BTreeMap<Arm, SuiteCounts>,
    pub usual: BTreeMap<String, Estimate>,
    pub rework: BTreeMap<(Cli, String), f64>,
    pub outcomes: BTreeMap<(String, Metric), BTreeMap<Arm, Levels>>,
    pub partners: BTreeMap<(String, String, String), PartnerEffect>,
    pub recent: Vec<(i64, Value)>,
    pub shadow: BTreeMap<String, [usize; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Quality,
    Catch,
    Precision,
    Reliability,
    Cost,
}
