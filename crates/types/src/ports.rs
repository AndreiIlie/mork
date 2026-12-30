//! A project's ports, or ranges of them, its walls may reach (4.1).

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// A port, or a range of them, `"<from>-<to>"` (4.1): from 1 to 65535, `from` no more than `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub from: u16,
    pub to: u16,
}

impl Ports {
    /// `"<from>-<to>"`, or one port's number as text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let port = |t: &str| t.trim().parse::<u16>().ok().filter(|p| *p > 0);
        let (from, to) = match text.split_once('-') {
            Some((a, b)) => (port(a), port(b)),
            None => (port(text), port(text)),
        };
        match (from, to) {
            (Some(from), Some(to)) if from <= to => Ok(Self { from, to }),
            _ => Err(format!("{text:?} isn't a port (1 to 65535) or a range \"<from>-<to>\" with from <= to")),
        }
    }

    /// Each port of these, once.
    pub fn each(all: &[Self]) -> BTreeSet<u16> {
        all.iter().flat_map(|r| r.from..=r.to).collect()
    }

    /// These without `port`: a range that holds it is split.
    pub fn without(all: &[Self], port: u16) -> Vec<Self> {
        let parts = |r: &Self| {
            if !(r.from..=r.to).contains(&port) {
                return vec![*r];
            }
            let below = (r.from < port).then(|| Self { from: r.from, to: port - 1 });
            let above = (port < r.to).then(|| Self { from: port + 1, to: r.to });
            below.into_iter().chain(above).collect()
        };
        all.iter().flat_map(parts).collect()
    }
}

impl fmt::Display for Ports {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.from == self.to { write!(f, "{}", self.from) } else { write!(f, "{}-{}", self.from, self.to) }
    }
}

impl Serialize for Ports {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.from == self.to { s.serialize_u16(self.from) } else { s.collect_str(self) }
    }
}

impl<'de> Deserialize<'de> for Ports {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(i64),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Number(n) => Self::parse(&n.to_string()),
            Raw::Text(t) => Self::parse(&t),
        }
        .map_err(serde::de::Error::custom)
    }
}
