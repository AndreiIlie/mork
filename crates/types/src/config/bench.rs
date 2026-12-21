//! Cold-start estimates from the Artificial Analysis Intelligence Index (v5.0.2, November 2026),
//! updated for GPT-6.3 Astra, Gemini Helium, Claude Opus 5.6 and Sonnet 5.6 (v5.1, December 2026).

use super::seats::{ASTRA, ASTRA_63, CARBON, HELIUM, HYDROGEN, NEON, OPUS_56, SONNET, SONNET_56};
use super::{Cli, Effort, OPUS, SOL};

pub const FAMILY_PRECISION: f64 = 1.75;
pub const ARM_PRECISION: f64 = 7.0;
pub const SHORT_CEILING: u32 = 88;
/// Weekly spare under `burn` and `save`, before the five-hour cap.
pub const BURN_SPARE: u32 = 100;
pub const SAVE_SPARE: u32 = 0;

/// The bounds a pool's quota factor is kept between, before its stance (fac-835).
pub const FACTOR_FLOOR: f64 = 0.2;
pub const FACTOR_CEILING: f64 = 4.0;
pub const BURN_FACTOR: f64 = 0.2;

/// Default quota points per API dollar for built-in pools; Vibe has no built-in default.
pub fn points_per_dollar(cli: Cli, bucket: &str) -> Option<f64> {
    match cli {
        Cli::Codex => Some(0.21),
        Cli::Claude if bucket == "fable" => Some(0.17),
        Cli::Claude => Some(0.06),
        Cli::Agy if bucket == "account" => Some(0.11),
        Cli::Agy => Some(2.2),
        Cli::Vibe => None,
    }
}

/// A pool's 5h points per API dollar as a multiple of its weekly rate, from the journal's 5h windows against the
/// configured weekly rates (fac-899): Codex reports no 5h share, so it takes Claude's; Vibe has no 5h window.
pub fn five_hour_multiple(cli: Cli, bucket: &str) -> Option<f64> {
    match cli {
        Cli::Agy if bucket == "account" => Some(3.2),
        Cli::Agy => Some(2.0),
        Cli::Claude | Cli::Codex => Some(3.6),
        Cli::Vibe => None,
    }
}

/// Reasoning index at the given effort, shared across providers of the same model.
pub fn benchmark(model: &str, effort: Effort) -> Option<f64> {
    let ladder: &[f64] = match model {
        "claude-fable-5-2" => &[53.89, 56.32, 61.87, 62.22, 64.77],
        OPUS_56 => &[58.71, 58.91, 61.2, 61.99, 64.82],
        OPUS => &[34.75, 48.26, 51.79, 57.52, 59.12],
        SONNET_56 => &[45.92, 49.07, 54.25, 57.4, 59.14],
        SONNET => &[25.60, 30.87, 41.48, 49.87, 54.73],
        "claude-haiku-5-5" => &[18.62, 24.60, 29.98, 34.59, 36.54],
        ASTRA_63 => &[43.24, 57.24, 61.05, 62.17, 64.03],
        ASTRA => &[45.65, 57.05, 60.29, 61.76, 62.19],
        SOL => &[40.55, 52.43, 54.84, 55.63, 57.26],
        "gpt-6.1-terra" => &[29.42, 38.11, 42.54, 45.25, 51.39],
        NEON => &[44.08, 54.91, 59.82, 61.55],
        CARBON => &[54.17, 58.36, 60.13],
        HYDROGEN => &[26.89, 41.13, 50.99, 54.07],
        HELIUM => &[25.11, 39.92, 49.81, 54.76],
        _ => return None,
    };
    ladder.get(Effort::ALL.iter().position(|e| *e == effort)?).copied()
}
