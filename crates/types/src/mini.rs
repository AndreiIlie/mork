//! What the engine and a container's Mini-Mork say to each other: one JSON object per line. A Mini-Mork outlives the
//! engine's build, so a new form of either side is a new protocol number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::container::{Container, Phase};
use crate::job::Live;
use crate::ports::Ports;
use crate::relay;

/// The protocol a Mini-Mork of this build speaks. It covers what both keep in a turn's job folder too: its files' names, a
/// delivered message, `claim.json`, `exit.json` and `container-turn.json`; and the login file a turn is handed.
pub const PROTOCOL: u32 = 3;

/// The protocols this build's engine speaks.
pub const PROTOCOLS: &[u32] = &[PROTOCOL];

/// One turn, as its container's Mini-Mork runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub container: Recorded,
    /// The path of the turn's job folder.
    pub job: String,
    pub argv: Vec<String>,
    /// What its CLI gets beside the container's own environment.
    pub env: BTreeMap<String, String>,
    pub live: Live,
}

/// What the engine asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    Hello {
        protocol: u32,
    },
    /// Make, check or start the container.
    Ready(Recorded),
    /// Run the turn of job folder `job` in the container, or go on with it: asked again, it changes nothing.
    Run(Box<Run>),
    /// Remove the container, then end.
    Retire(Recorded),
    /// End, and leave the container.
    Leave,
    /// Take the requests of the container Docker knows by this ID, and pass them on over this connection. Its new
    /// connections to the host's loopback reach `host_ports` alone, from now on and also without the engine.
    Serve {
        id: String,
        host_ports: Vec<Ports>,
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
    /// The ports it opens on its own loopback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_ports: Vec<Ports>,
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
            host_ports: c.host_ports.clone(),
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
    /// It is checked and runs; `started` when this check started it, `since` when Docker last did.
    Ready {
        started: bool,
        since: String,
    },
    /// A running turn can't be reached for now: nothing of it is settled or run again.
    Away {
        words: String,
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
