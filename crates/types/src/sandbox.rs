//! The Docker Sandbox a pilot card's builder runs in, as the state keeps it.

use serde::{Deserialize, Serialize};

use crate::{CardId, ProjectId, Sha};

/// A card's sandbox, from its start until the sandbox is removed: at most one exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    pub card: CardId,
    pub run: u32,
    pub project: ProjectId,
    pub cpus: u32,
    pub memory: String,
    /// The host port kept for this sandbox alone.
    pub port: u16,
    /// The commit its clone starts at, known once the base is fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Sha>,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm: Option<Vm>,
    /// The protocol of the relay installed in it, known once a command from inside was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<u32>,
    /// Proven and up since the last turn began: the next one may start.
    #[serde(default)]
    pub checked: bool,
    /// Docker had stopped it since the last turn began, and with it every script left running.
    #[serde(default)]
    pub restarted: bool,
    /// The commit the card's clone on the host was last made at from this sandbox's work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone: Option<Sha>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Creating,
    Live,
    Retiring,
}

/// What Mork chose for a sandbox before asking Docker for it, and the ID Docker gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vm {
    pub name: String,
    pub key: Key,
    /// The canonical path of the Git repository made for this sandbox alone.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// The secret a sandbox's requests carry.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Key(pub String);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(hidden)")
    }
}

/// A step of making a sandbox ready, each a job of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Create,
    Start,
}
