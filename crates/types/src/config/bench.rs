//! Cold-start estimates from Mork's common Artificial Analysis v5.1 seven-evaluation general composite
//! (2026-12-23), not the published Intelligence Index.

use super::seats::{ASTRA, ASTRA_63, CARBON, HELIUM, HYDROGEN, MISTRAL_5_FLASH, NEON, OPUS_56, SONNET, SONNET_56};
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

const BENCHMARKS: &[(&str, [Option<f64>; 5])] = &[
    ("claude-fable-5-2", [Some(50.85), Some(53.88), Some(58.93), Some(59.45), Some(62.25)]),
    (OPUS_56, [Some(60.30), Some(60.33), Some(62.82), Some(63.60), Some(66.61)]),
    (OPUS, [Some(30.30), Some(42.69), Some(45.89), Some(52.35), Some(54.06)]),
    (SONNET_56, [Some(46.23), Some(49.48), Some(55.03), Some(58.30), Some(59.92)]),
    (SONNET, [Some(20.05), Some(24.11), Some(34.28), Some(43.72), Some(49.91)]),
    ("claude-haiku-5-5", [Some(14.60), Some(18.05), Some(22.14), Some(27.22), Some(30.22)]),
    (ASTRA_63, [Some(39.38), Some(55.00), Some(58.44), Some(59.56), Some(62.08)]),
    (ASTRA, [Some(43.66), Some(54.51), Some(56.90), Some(58.90), Some(59.70)]),
    (SOL, [Some(35.55), Some(47.93), Some(51.40), Some(51.82), Some(54.03)]),
    ("gpt-6.1-terra", [Some(24.00), Some(33.03), Some(37.62), Some(41.00), Some(47.60)]),
    ("gpt-6-luna", [Some(8.20), None, None, None, Some(20.19)]),
    (NEON, [Some(38.31), Some(50.89), Some(57.80), Some(60.07), None]),
    (CARBON, [Some(50.06), Some(54.07), Some(55.91), None, None]),
    (HYDROGEN, [Some(21.35), Some(34.90), Some(46.51), Some(50.03), None]),
    (HELIUM, [Some(22.47), Some(37.72), Some(49.16), Some(54.35), None]),
    (MISTRAL_5_FLASH, [None, None, None, None, Some(31.83)]),
];

/// Common AA v5.1 seven-evaluation general composite at the given effort, shared across providers;
/// not the published Intelligence Index.
pub fn benchmark(model: &str, effort: Effort) -> Option<f64> {
    let (_, ladder) = BENCHMARKS.iter().find(|(id, _)| *id == model)?;
    let pos = Effort::ALL.iter().position(|e| *e == effort)?;
    ladder[pos]
}
