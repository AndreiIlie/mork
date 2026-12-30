//! The files and folders attached to a board card: part of its specification, kept by Mork as numbered whole versions.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::state::Sender;
use crate::{CardId, ProjectId};

/// The most bytes a card's set holds.
pub const MOST_BYTES: u64 = 256 << 20;
/// The most files and folders a card's set holds, a folder counted whether or not it is empty.
pub const MOST_ENTRIES: usize = 5000;
/// The longest relative path in a set, in bytes.
pub const MOST_PATH: usize = 1024;

/// A card's current set, kept by its project and id. It stays, empty, once everything is detached, so no version number is used twice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachments {
    pub card: CardId,
    pub project: ProjectId,
    pub version: u64,
    pub items: Vec<Item>,
    /// Sorted by path.
    pub files: Vec<Entry>,
    /// The PRs of its card's runs whose records another project's run under the same id replaced: their reviews keep
    /// these files.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub prs: BTreeSet<u64>,
    /// Who made this version, and when.
    pub by: Sender,
    pub at_ms: i64,
}

/// One attached file or folder, by its top-level name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub by: Sender,
    pub at_ms: i64,
}

/// A file of the set as Mork kept it; an empty folder's path ends in `/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub modified_ns: i64,
}

impl Entry {
    pub fn is_folder(&self) -> bool {
        self.path.ends_with('/')
    }

    /// The top-level name it is attached under.
    pub fn item(&self) -> &str {
        item(&self.path)
    }
}

/// The top-level name `path` is attached under.
pub fn item(path: &str) -> &str {
    path.split('/').next().unwrap_or_default()
}

/// The folders a set's path names: those above a file, and an empty folder itself.
pub fn folders(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(at, _)| &path[..at])
}

/// Why a set can't hold this many files and folders, or bytes.
pub fn limit_refusal(entries: usize, bytes: u64) -> Option<String> {
    let most = MOST_BYTES >> 20;
    (entries > MOST_ENTRIES || bytes > MOST_BYTES)
        .then(|| format!("a card's attachments hold at most {MOST_ENTRIES} files and folders, and {most} MiB"))
}

impl Attachments {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Its files and folders, those that hold others included.
    pub fn entries(&self) -> usize {
        let folders: BTreeSet<&str> = self.files.iter().flat_map(|f| folders(&f.path)).collect();
        folders.len() + self.files.iter().filter(|f| !f.is_folder()).count()
    }

    /// The listing kept beside the files.
    pub fn listing(&self) -> String {
        let mut out = format!("{} version {}: size in bytes, then path\n", self.card, self.version);
        for f in &self.files {
            out.push_str(&format!("{}\t{}\n", f.size, f.path));
        }
        out
    }
}

/// Why `path` can't be a path of a set: it must be relative, plain and printable. An empty folder's ends in `/`.
pub fn path_refusal(path: &str) -> Option<String> {
    let plain = path.strip_suffix('/').unwrap_or(path);
    if path.len() > MOST_PATH {
        return Some(format!("a path is over {MOST_PATH} bytes: {}…", path.chars().take(80).collect::<String>()));
    }
    if path.chars().any(char::is_control) {
        return Some(format!("a name holds a control character: {path:?}"));
    }
    let wrong = plain.split('/').any(|part| matches!(part, "" | "." | ".."));
    wrong.then(|| format!("{path:?} isn't a plain relative path"))
}
