//! What the engine and a container's Mini-Mork say to each other: one JSON object per line. A Mini-Mork outlives the
//! engine's build, so a new form of either side is a new protocol number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Sha;
use crate::container::{Container, Phase};
use crate::job::Live;
use crate::ports::Ports;
use crate::relay;

/// The protocol a Mini-Mork of this build speaks. It covers what both keep in a turn's job folder too: its files' names, a
/// delivered message, `claim.json`, `exit.json` and `container-turn.json`; and the login file a turn is handed.
pub const PROTOCOL: u32 = 8;

/// The protocols this build's engine speaks.
pub const PROTOCOLS: &[u32] = &[PROTOCOL];

/// One turn, or one piece of Mork's own work, as its container's Mini-Mork runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub container: Recorded,
    /// The path of its job folder.
    pub job: String,
    pub argv: Vec<String>,
    /// What its CLI gets beside the container's own environment.
    pub env: BTreeMap<String, String>,
    /// How its CLI's input is spoken. None for Mork's own work, which has no input and signs in to nothing.
    pub live: Option<Live>,
    /// The folder of the container it starts in, or the image's own.
    pub cwd: Option<String>,
}

/// A card's preview, as its builder's Mini-Mork runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    /// The engine's own number for this start: what is said of it names it.
    pub n: u64,
    pub container: Recorded,
    pub port: u16,
    /// Run by `sh`.
    pub command: String,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

/// Where another seat of the card finds its preview: `port` on its own loopback leads to container `container`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub port: u16,
    pub container: String,
}

/// What a container's removal keeps first: its builder's unfinished work, for the project's records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keep {
    /// The card's project, whose records have it.
    pub project: crate::ProjectId,
    pub run: u32,
    /// The commits the host already has.
    pub known: Vec<Sha>,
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
    /// Run what job folder `job` holds in the container, or go on with it: asked again, it changes nothing.
    Run(Box<Run>),
    /// Stop the container without removing it, then end.
    Stop(Recorded),
    /// Remove the container, then end.
    Retire(Recorded),
    /// End, and leave the container.
    Leave,
    /// Take the requests of the container Docker knows by this ID, and pass them on over this connection. Its new
    /// connections to the host's loopback reach `host_ports` alone, from now on and also without the engine.
    Serve {
        id: String,
        host_ports: Vec<Ports>,
        preview: Option<Peer>,
    },
    /// Start the card's preview, ending the one before it. It ends with this connection.
    Preview(Box<Preview>),
    /// End the card's preview.
    PreviewStop {
        n: u64,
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
    /// The protocol its Mini-Mork spoke, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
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
            protocol: c.protocol,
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
    /// It is checked and runs; `started` when this check started it, `since` when Docker last did. `left` says why no turn
    /// may start there: a copy of Vibe's login may be left in it.
    Ready {
        started: bool,
        since: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        left: Option<String>,
    },
    /// A running turn can't be reached for now: nothing of it is settled or run again.
    Away {
        words: String,
    },
    /// It stopped after it was ready.
    Stopped,
    /// It stopped on request to wait between runs of a completed PR review.
    Parked,
    /// It can't be used. `gone` when Docker has no such container any more.
    Failed {
        words: String,
        gone: bool,
    },
    Retired {
        found: bool,
    },
    /// The preview's command was started.
    PreviewUp {
        n: u64,
    },
    /// The preview ended or never began, with why, or its stop is done: its port is closed.
    PreviewDown {
        n: u64,
        words: String,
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
