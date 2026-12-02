//! Configured web forwards (fac-35, fac-721); SSH resolves each configured alias with the operator's own config.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelView {
    pub tunnel_id: String,
    pub name: String,
    pub url: Option<String>,
    pub status: TunnelStatus,
}

/// The owned SSH connection's state; an open connection does not prove the remote app's health.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelStatus {
    #[default]
    Closed,
    Opening,
    Open,
    Closing,
    Failed(String),
    Dropped(String),
}
