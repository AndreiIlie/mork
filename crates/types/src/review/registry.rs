//! The findings of a container card's review, each the folder its author wrote (fac-1028): who raised it, every version
//! collected from the author's clone, and the one accepted, which its fixer and its author then both get.

use serde::{Deserialize, Serialize};

use crate::CardId;
use crate::reply::Finding;

/// Every finding collected from a review's seats, and what the reviewed card's builder was given of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    /// In number order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Entry>,
    /// The builder's, as of its last request: each accepted finding that was open then. None once another review of its
    /// card gave it others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given: Vec<Given>,
}

/// One finding's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub n: u32,
    /// Its author, who alone revises it: a reviewer's name (`reviewer-2`), or `foreman`.
    pub by: String,
    /// What its author called it under `new/`.
    pub name: String,
    /// Oldest first.
    pub versions: Vec<Version>,
    /// The hash of the version its author and the foreman work with.
    pub current: String,
    /// The hash of the version the latest verdict that named it accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<String>,
}

/// One content of a finding's folder, which the host keeps under its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub hash: String,
    /// The round it was collected in.
    pub round: u32,
    pub finding: Finding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Given {
    pub n: u32,
    pub hash: String,
}

impl Registry {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.given.is_empty()
    }

    pub fn entry(&self, n: u32) -> Option<&Entry> {
        self.entries.iter().find(|e| e.n == n)
    }
}

impl Entry {
    /// What its folder says at its current version.
    pub fn finding(&self) -> Option<&Finding> {
        self.versions.iter().find(|v| v.hash == self.current).map(|v| &v.finding)
    }
}

/// The findings that a turn starts with in its seat's clone, and whether the seat writes any: what its container is
/// handed, and what the turn's end is compared with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    /// The review they belong to.
    pub review: CardId,
    /// Where the clone is in the container.
    pub clone: String,
    /// The seat's own folders are brought out once its turn ended.
    pub writes: bool,
    pub folders: Vec<HandedFolder>,
    /// The seat's own that were numbered, whatever became of them, by what each was under `new/` then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numbered: Vec<Numbered>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedFolder {
    pub n: u32,
    pub hash: String,
    /// The seat wrote it, and may revise it.
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Numbered {
    pub n: u32,
    pub name: String,
    pub hash: String,
}

impl Handed {
    /// The file of a turn's `io/` folder that holds it.
    pub const FILE: &str = "findings.json";

    pub fn folder(&self, n: u32) -> Option<&HandedFolder> {
        self.folders.iter().find(|f| f.n == n)
    }
}
