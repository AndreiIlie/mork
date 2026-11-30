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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fault {
    #[default]
    None,
    #[serde(alias = "planner")]
    Foreman,
    Builder,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixedRun {
    pub card: crate::CardId,
    pub run: u32,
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

#[derive(Debug)]
pub struct RecentRoute {
    pub seq: i64,
    pub time_ms: i64,
    pub data: Value,
}

#[derive(Debug, Default)]
pub struct Statistics {
    pub fits: BTreeMap<String, Fit>,
    pub suites: BTreeMap<Arm, Estimate>,
    pub outcomes: BTreeMap<(String, Metric), BTreeMap<Arm, Levels>>,
    pub recent: Vec<RecentRoute>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Catch,
    Precision,
}

#[derive(Debug, Default)]
pub struct Costs {
    pub pairs: BTreeMap<String, BTreeMap<Arm, Estimate>>,
    pub roles: BTreeMap<String, Estimate>,
}

impl Costs {
    /// The expected whole-seat cost in dollars based on measured runs.
    pub fn expected(&self, role: &str, arm: &Arm) -> f64 {
        self.pairs
            .get(role)
            .and_then(|pairs| pairs.get(arm))
            .or_else(|| self.roles.get(role))
            .map_or(0.0, |cost| cost.mean(0.0))
    }
}
