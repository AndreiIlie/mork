//! Cold-start estimates from the Artificial Analysis Intelligence Index v5.0.2, November 2026.

use super::seats::{ASTRA, CARBON, HYDROGEN, NEON, SONNET};
use super::{Cli, Effort, OPUS, SOL};

pub const HARDNESS: f64 = -4.0;
pub const FAMILY_PRECISION: f64 = 1.75;
pub const ARM_PRECISION: f64 = 7.0;
pub const PRICE: f64 = 0.10;
pub const PRICE_FLOOR: f64 = 0.02;
pub const SHORT_CEILING: u32 = 88;
/// The spare a pool counts for under the `burn` and `save` stances (fac-794).
pub const BURN_SPARE: u32 = 100;
pub const SAVE_SPARE: u32 = 0;
pub const GATE_MARGIN: f64 = 0.5;
pub const USUAL_COST: f64 = 15.0;
/// The benchmark index a supporting seat's pair needs, and its rise per unit of researcher hardness above neutral.
pub const SUPPORT_INDEX: f64 = 40.0;
pub const RESEARCH_INDEX_RISE: f64 = 20.0;
/// The share of measured tool calls a supporting seat's pair must complete.
pub const TOOL_RELIABILITY: f64 = 0.90;

pub fn points_per_dollar(cli: Cli, bucket: &str) -> (f64, f64) {
    match cli {
        Cli::Codex => (0.21, 1.0),
        Cli::Claude if bucket == "fable" => (0.25, 1.6),
        Cli::Claude => (0.10, 1.6),
        Cli::Agy if bucket == "account" => (0.15, 0.5),
        Cli::Agy => (0.15, 2.0),
    }
}

/// Reasoning index and USD per task at the given effort, shared across providers of the same model.
pub fn benchmark(model: &str, effort: Effort) -> Option<(f64, f64)> {
    let ladder: &[(f64, f64)] = match model {
        "claude-fable-5-2" => &[(53.89, 3.10), (56.32, 3.80), (61.87, 9.08), (62.22, 14.83), (64.77, 26.54)],
        OPUS => &[(34.75, 0.98), (48.26, 2.45), (51.79, 3.46), (57.52, 6.05), (59.12, 10.04)],
        SONNET => &[(25.60, 0.51), (30.87, 0.78), (41.48, 1.64), (49.87, 4.09), (54.73, 10.02)],
        "claude-haiku-5-5" => &[(18.62, 0.0438), (24.60, 0.0918), (29.98, 0.16), (34.59, 0.25), (36.54, 0.41)],
        ASTRA => &[(45.65, 0.66), (57.05, 1.62), (60.29, 2.07), (61.76, 2.52), (62.19, 4.00)],
        SOL => &[(40.55, 0.18), (52.43, 0.41), (54.84, 0.56), (55.63, 0.65), (57.26, 1.01)],
        "gpt-6.1-terra" => &[(29.42, 0.0713), (38.11, 0.17), (42.54, 0.26), (45.25, 0.40), (51.39, 0.96)],
        NEON => &[(44.08, 0.88), (54.91, 1.90), (59.82, 3.74), (61.55, 6.44)],
        CARBON => &[(54.17, 7.19), (58.36, 6.59), (60.13, 7.76)],
        HYDROGEN => &[(26.89, 0.37), (41.13, 0.80), (50.99, 1.87), (54.07, 3.16)],
        _ => return None,
    };
    ladder.get(Effort::ALL.iter().position(|e| *e == effort)?).copied()
}

/// Converts benchmark dollars to spare percentage points for the quota pool a model spends.
pub fn cost_scale(cli: Cli, bucket: &str) -> f64 {
    match cli {
        Cli::Codex => 13.0,
        Cli::Agy if bucket == "account" => 2.0,
        Cli::Claude if bucket == "fable" => 8.75,
        Cli::Claude | Cli::Agy => 3.5,
    }
}
