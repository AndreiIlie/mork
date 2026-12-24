use serde::{Deserialize, Serialize};

/// `[projects.<name>.container]`: the seats of the project's report cards run in Docker containers of this image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerConfig {
    /// A local image, by name or ID: it is never pulled.
    pub image: String,
}
