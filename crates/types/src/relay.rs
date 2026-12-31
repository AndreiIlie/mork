//! What the relay in a container and the host say to each other: a command's words one way, the lines to print the other.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::protocol::ErrorBody;

/// The longest request body.
pub const MAX_BODY: usize = 2 << 20;

/// One command as typed in the container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The words after `mork`.
    pub words: Vec<String>,
    /// The folder they were typed in.
    pub cwd: String,
    /// Each file a `--<name>-file` word names, `-` being standard input.
    pub files: BTreeMap<String, File>,
}

/// The one line a container's `mork` sends its Mini-Mork, answered by [`Line`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// The ID every try of the request shares.
    pub id: String,
    pub request: Request,
}

/// The line a container's process sends its Mini-Mork instead of a [`Sent`], to reach `port` on the host's loopback:
/// one byte back accepts it, and the connection then carries that port's bytes. A refusal closes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    pub port: u16,
}

/// The line that `mork container-preview` sends its Mini-Mork instead of a [`Sent`], for the preview's start `preview`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub preview: u64,
    /// The browser's connection that this one carries; none on the connection that lasts as long as the preview.
    pub carries: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum File {
    Text(String),
    /// Why it couldn't be read.
    Unread(String),
}

/// A line of the host's answer. Only one with the request's own ID counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    #[serde(flatten)]
    pub said: Said,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Said {
    /// Why the command waits.
    Waiting(String),
    /// Mork can't take it just now: the same request is sent again.
    Again(String),
    Done {
        out: String,
        err: String,
        code: i32,
    },
}

/// The answer of a command that changed something, saved with its effect and given to each repeat of its request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    /// `<container name>/<request ID>`.
    pub id: String,
    /// The request body's SHA-256: the same ID with another body is refused.
    pub hash: String,
    pub answer: Result<serde_json::Value, ErrorBody>,
}
