use serde::{Deserialize, Serialize};

/// How a `say` reaches an agent running a turn (fac-78).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// Read at its next turn, as every message is.
    Queued,
    /// Its running turn is cut, and its next one starts with the message.
    Now,
}

/// A deliverable or a task picked by its number, from 1, or by its name or text (fac-255).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Pick {
    N(u64),
    Name(String),
}

impl From<u64> for Pick {
    fn from(n: u64) -> Self {
        Self::N(n)
    }
}

impl Pick {
    /// The number it stands for: a number, or a name of digits alone.
    pub fn number(&self) -> Option<u64> {
        match self {
            Self::N(n) => Some(*n),
            Self::Name(s) => s.trim().parse().ok(),
        }
    }
}

/// A string or an array of strings. Plans also accept lines or an encoded array in a string (fac-417).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TextList {
    Text(String),
    Items(Vec<String>),
}
