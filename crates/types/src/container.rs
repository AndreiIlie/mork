//! The Docker container a seat runs in, as the state keeps it.

use serde::{Deserialize, Serialize};

use crate::ports::Ports;
use crate::{AgentKey, CardId, ProjectId, Sha};

/// One seat's container, from before Docker is asked for it until it is removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    /// Random; also Docker's name for it and its folder's.
    pub name: String,
    pub agent: AgentKey,
    pub card: CardId,
    pub run: u32,
    pub project: ProjectId,
    /// The Unix socket of the Docker it was made on.
    pub docker: String,
    /// The image as the project's section named it.
    pub image: String,
    /// What opens on its own loopback at each of its starts: the project's `host_ports` when it was named, and its card's
    /// preview port, which the builder's own container leaves free instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_ports: Vec<Ports>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_id: Option<String>,
    /// Docker's ID of it, saved before it is started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The protocol its Mini-Mork speaks, known since its first answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    pub phase: Phase,
    /// When Docker last started it, in Docker's own words, as its last check read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// Checked since its Mini-Mork was last connected to, and not seen to stop.
    #[serde(default)]
    pub up: bool,
    /// Docker had stopped it since its seat's last turn, and with it every script left running.
    #[serde(default)]
    pub restarted: bool,
    /// The commit Mork left the seat's clone at, or last took from it. None until the clone is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stands: Option<Sha>,
    /// The newest commit of the card that Mork brought into the clone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<Sha>,
    /// The review round a review seat's clone was made for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// The tag of the candidate that it verifies, a standalone review's or a full card's: no seat is behind such a container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Creating,
    Live,
    /// Stopping between runs of a completed PR review: its Mini-Mork stops Docker and ends.
    Stopping,
    /// Stopped and kept between runs of a completed PR review while its PR stays open.
    Stopped,
    /// Docker no longer has it, or has someone else's under its name: `resume` replaces it.
    Gone,
    Retiring,
}
