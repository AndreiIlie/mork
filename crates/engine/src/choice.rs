//! The score table the engine chooses seats' models and efforts from, shipped in Mork's code (fac-835).

use mork_types::choice::Scores;

const SHIPPED: &str = include_str!("choice/scores.json");

/// The shipped table, read at startup: an error stops it.
pub fn shipped() -> Result<Scores, String> {
    Scores::parse(SHIPPED).map_err(|e| format!("the shipped score table: {e}"))
}
