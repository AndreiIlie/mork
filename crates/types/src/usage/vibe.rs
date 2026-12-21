use serde::{Deserialize, Serialize};

/// Verified monthly Vibe allowance from `/v1/billing/budget`, kept in memory only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VibeBudget {
    pub amount: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    pub reset_ms: i64,
    pub seen_ms: i64,
}

/// Verified Vibe allowance and derived monthly rate exposed in `mork ctl usage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VibeBudgetView {
    pub amount: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_per_dollar: Option<f64>,
}
