//! What the engine and a container's Mini-Mork say to each other: one JSON object per line. A Mini-Mork outlives the
//! engine's build, so a new form of either side is a new protocol number.

use serde::{Deserialize, Serialize};

use crate::container::{Container, Phase};
use crate::relay;

/// The protocol a Mini-Mork of this build speaks.
pub const PROTOCOL: u32 = 1;

/// The protocols this build's engine speaks.
pub const PROTOCOLS: &[u32] = &[PROTOCOL];

/// What the engine asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    Hello {
        protocol: u32,
    },
    /// Make, check or start the container.
    Ready(Recorded),
    /// Remove the container, then end.
    Retire(Recorded),
    /// End, and leave the container.
    Leave,
    /// Take the requests of the container Docker knows by this ID, and pass them on over this connection.
    Serve {
        id: String,
    },
    /// What the caller of request `n` is told.
    Answer {
        n: u64,
        said: relay::Said,
    },
}

/// What the state holds of the container: the Mini-Mork keeps nothing of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recorded {
    pub docker: String,
    pub agent: String,
    pub image: String,
    pub id: Option<String>,
    /// It was up once: work may be in it.
    pub live: bool,
}

impl Recorded {
    pub fn of(c: &Container) -> Self {
        Self {
            docker: c.docker.clone(),
            agent: c.agent.to_string(),
            image: c.image.clone(),
            id: c.id.clone(),
            live: c.phase != Phase::Creating,
        }
    }
}

/// What a Mini-Mork answers or tells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Said {
    Hello {
        protocol: u32,
        container: String,
    },
    /// The container exists, not started yet: the engine saves its ID and asks again.
    Created {
        id: String,
        image_id: String,
        adopted: bool,
    },
    /// It is checked and runs; `started` when this check started it.
    Ready {
        started: bool,
    },
    /// It stopped after it was ready.
    Stopped,
    /// It can't be used. `gone` when Docker has no such container any more.
    Failed {
        words: String,
        gone: bool,
    },
    Retired {
        found: bool,
    },
    /// A process of the container sent a request: `n` is the Mini-Mork's own number for this try of it.
    Asked {
        n: u64,
        /// The ID every try of it shares.
        request: String,
        /// The SHA-256 of the line it came in.
        hash: String,
        typed: relay::Request,
    },
}
