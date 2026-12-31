use serde::{Deserialize, Serialize};

/// An installation that Mork's own host programs use; `bin`, a folder inside it, joins their `PATH`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toolchain {
    pub path: String,
    #[serde(default)]
    pub bin: Option<String>,
}
