use serde::{Deserialize, Serialize};

/// `[projects.<name>.sandbox]`: the project's full-card builders run in a Docker Sandbox with these limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxConfig {
    pub cpus: u32,
    /// As `sbx --memory` takes it: a whole number followed by `m` or `g`.
    pub memory: String,
}
