use serde::{Deserialize, Serialize};

/// Existing tests and assertions flagged against a round's base.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestChanges {
    #[serde(default, rename = "test_changes", skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    /// Keys in flag order, absent when the report provided none.
    #[serde(default, rename = "test_change_keys", skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}
