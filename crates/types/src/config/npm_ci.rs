// A project's wall inputs that sit beside its commands: its toolchains and its `npm ci` snapshots (fac-986).

use serde::{Deserialize, Serialize};

/// A toolchain bound read-only into every wall; `bin`, a folder inside it, joins `PATH`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Toolchain {
    pub path: String,
    #[serde(default)]
    pub bin: Option<String>,
    #[serde(default)]
    pub hide: Vec<String>,
}

/// `[projects.<name>.npm_ci]`: `command` fills a snapshot from the committed `package.json`, lockfile, `.npmrc`
/// and `inputs` alone; each checkout copies it and runs `after` instead of `install`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmCi {
    pub command: String,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub after: String,
    #[serde(default = "d_keep")]
    pub keep: u64,
}

fn d_keep() -> u64 {
    3
}
