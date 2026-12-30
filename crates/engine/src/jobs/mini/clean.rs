//! `mork container-clean`: in a seat's container, removes the copy of Vibe's login that a turn may have left there.

use serde::{Deserialize, Serialize};

use super::record::TurnDir;

/// What became of the copy.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Cleaned {
    Removed,
    /// A turn's holder lives: a copy is its own, and goes with it.
    Held,
    Failed(String),
}

pub fn main() -> i32 {
    let cleaned = match TurnDir::any_held() {
        Err(e) => Cleaned::Failed(e.to_string()),
        Ok(true) => Cleaned::Held,
        Ok(false) => super::vibe_home::cleared().map_or_else(Cleaned::Failed, |()| Cleaned::Removed),
    };
    match serde_json::to_string(&cleaned) {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(e) => {
            eprintln!("container-clean: {e}");
            1
        }
    }
}
