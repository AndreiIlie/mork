//! A seat's own container on the Docker Engine API: created with its two read-only mounts under the agents' cgroup,
//! on a network of its own, compared with what was recorded of it, and stopped.

use std::collections::BTreeMap;

use mork_types::config::Ports;
use serde::Deserialize;
use serde_json::{Value, json};

use super::AttachError;
use super::client::{ContainerInspect, DockerClient, validate_container_id};
use super::http::docker_http_error;
use super::rootless::SLICE;

/// The label holding the container's name in Mork's state.
pub const LABEL: &str = "mork.container";
/// The label holding the name of a container that builds Mork, which no state records.
pub const BUILD_LABEL: &str = "mork.build";
/// The label holding the name of a container that makes one candidate, which no state records.
pub const CANDIDATE_LABEL: &str = "mork.candidate";
/// Where the seat's socket folder is mounted.
pub const SOCKET_DIR: &str = "/run/mork";
/// Where the container's copy of the build is mounted.
pub const BINARY: &str = "/usr/local/bin/mork";

// How many ranges are tried for a network before Docker's refusal is final.
const TRIES: u16 = 64;

/// What a new container is made of.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    pub name: &'a str,
    pub agent: &'a str,
    pub image_id: &'a str,
    /// The host folder mounted at [`SOCKET_DIR`], and the build mounted at [`BINARY`].
    pub sockets: &'a str,
    pub binary: &'a str,
    /// The ports of the host's loopback it opens on its own.
    pub host_ports: &'a [Ports],
}

/// What the container of one build of Mork is made of.
#[derive(Debug, Clone, Copy)]
pub struct Build<'a> {
    pub name: &'a str,
    pub image_id: &'a str,
    pub script: &'a str,
    pub env: &'a [String],
}

/// What the container of one candidate is made of.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub name: &'a str,
    pub image_id: &'a str,
    pub job: &'a str,
    /// The host folder mounted at [`SOCKET_DIR`]: the build, as `mork`, and what the job is handed.
    pub folder: &'a str,
    pub env: &'a [String],
}

#[derive(Deserialize)]
struct Network {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Labels", default)]
    labels: Option<BTreeMap<String, String>>,
}

impl Network {
    fn is_owned(&self, name: &str, label: &str) -> bool {
        self.name == name && self.labels.as_ref().and_then(|l| l.get(label)).is_some_and(|l| l == name)
    }
}

// The `n`th /29 of 198.18.0.0/15, which no LAN should use: Docker's own ranges are few, and large enough to hide one.
fn subnet(n: u16) -> String {
    let n = n % (1 << 14);
    format!("198.{}.{}.{}/29", 18 + (n >> 13), (n >> 5) & 0xff, (n & 0x1f) << 3)
}

// Where a container's search for a free range begins: at a place its random name gives.
fn first_range(name: &str) -> u16 {
    name.rsplit('-').next().and_then(|hex| hex.get(..4)).and_then(|h| u16::from_str_radix(h, 16).ok()).unwrap_or(0)
}

impl ContainerInspect {
    /// Whether it is the container Mork made as `name` with its sockets in `sockets`, by more than its name.
    pub fn is_owned(&self, name: &str, sockets: &str) -> bool {
        self.labels.get(LABEL).is_some_and(|l| l == name)
            && self.mounts.iter().any(|m| m.destination == SOCKET_DIR && m.source == sockets && !m.writable)
    }
}

fn mount(source: &str, target: &str) -> Value {
    json!({"Type": "bind", "Source": source, "Target": target, "ReadOnly": true})
}

impl DockerClient {
    fn network(&self, name: &str) -> Result<Option<Network>, AttachError> {
        let r = self.call("GET", &format!("/networks/{}", validate_container_id(name)?), None)?;
        match r.status {
            200 => serde_json::from_slice(&r.body)
                .map(Some)
                .map_err(|e| AttachError::Protocol(format!("invalid network JSON: {e}"))),
            404 => Ok(None),
            status => Err(docker_http_error(status, &r.body)),
        }
    }

    // Whether Docker has the network made for container `name`. Another's of that name is never used.
    fn has_network(&self, name: &str, label: &str) -> Result<bool, AttachError> {
        match self.network(name)? {
            None => Ok(false),
            Some(found) if found.is_owned(name, label) => Ok(true),
            Some(_) => Err(AttachError::Protocol(format!("Docker's network {name} isn't the one Mork made"))),
        }
    }

    /// Makes the network of container `name`, on which nothing else ever is, unless an earlier try made it. `label`
    /// marks it as Mork's, [`LABEL`] or [`BUILD_LABEL`].
    pub fn ensure_network(&self, name: &str, label: &str) -> Result<(), AttachError> {
        if self.has_network(name, label)? {
            return Ok(());
        }
        let first = first_range(name);
        let mut tries = 0;
        loop {
            let body = json!({
                "Name": name,
                "Driver": "bridge",
                "EnableIPv6": false,
                "IPAM": {"Config": [{"Subnet": subnet(first.wrapping_add(tries))}]},
                "Labels": {label: name},
            });
            let r = self.call("POST", "/networks/create", Some(&body))?;
            if matches!(r.status, 200 | 201) {
                return Ok(());
            }
            let refused = docker_http_error(r.status, &r.body);
            // An earlier try's network came to be meanwhile.
            if r.status == 409 && self.has_network(name, label)? {
                return Ok(());
            }
            tries += 1;
            if tries == TRIES || !refused.to_string().contains("overlaps with") {
                return Err(refused);
            }
        }
    }

    /// Removes the network of container `name`, when Docker has it, and leaves another's of that name alone. The
    /// container goes first.
    pub fn remove_network(&self, name: &str, label: &str) -> Result<(), AttachError> {
        let Some(found) = self.network(name)?.filter(|n| n.is_owned(name, label)) else { return Ok(()) };
        let r = self.call("DELETE", &format!("/networks/{}", validate_container_id(&found.id)?), None)?;
        if matches!(r.status, 200 | 204 | 404) { Ok(()) } else { Err(docker_http_error(r.status, &r.body)) }
    }

    fn create(&self, name: &str, body: &Value) -> Result<(), AttachError> {
        let r = self.call("POST", &format!("/containers/create?name={}", validate_container_id(name)?), Some(body))?;
        if matches!(r.status, 200 | 201) { Ok(()) } else { Err(docker_http_error(r.status, &r.body)) }
    }

    /// Creates the container, not started: on its own network, no port published, no restart, the host's folders
    /// read-only.
    pub fn create_owned(&self, s: Spec<'_>) -> Result<(), AttachError> {
        let body = json!({
            "Image": s.image_id,
            "Entrypoint": [BINARY, "container-idle"],
            "Cmd": s.host_ports.iter().map(Ports::to_string).collect::<Vec<_>>(),
            "Labels": {LABEL: s.name, "mork.agent": s.agent},
            "HostConfig": {
                "Init": true,
                "NetworkMode": s.name,
                "CgroupParent": SLICE,
                "RestartPolicy": {"Name": "no"},
                "LogConfig": {"Type": "json-file", "Config": {"max-size": "1m", "max-file": "1"}},
                "Mounts": [mount(s.sockets, SOCKET_DIR), mount(s.binary, BINARY)],
            },
        });
        self.create(s.name, &body)
    }

    /// Creates the container of one build of Mork, not started: on its own network, with nothing of the host's in it. Its
    /// output reaches whoever attached before its start, and Docker keeps none.
    pub fn create_build(&self, b: Build<'_>) -> Result<(), AttachError> {
        let body = json!({
            "Image": b.image_id,
            "Entrypoint": ["/bin/sh", "-c"],
            "Cmd": [b.script],
            "Env": b.env,
            "OpenStdin": true,
            "StdinOnce": true,
            "AttachStdin": true,
            "AttachStdout": true,
            "AttachStderr": true,
            "Labels": {BUILD_LABEL: b.name},
            "HostConfig": {
                "Init": true,
                "NetworkMode": b.name,
                "CgroupParent": SLICE,
                "RestartPolicy": {"Name": "no"},
                "LogConfig": {"Type": "none"},
            },
        });
        self.create(b.name, &body)
    }

    /// Creates the container of one candidate, not started: on no network, with one folder of the host's, read-only. Its
    /// output reaches whoever attached before its start, and Docker keeps none.
    pub fn create_candidate(&self, c: Candidate<'_>) -> Result<(), AttachError> {
        let body = json!({
            "Image": c.image_id,
            "Entrypoint": [format!("{SOCKET_DIR}/mork"), "container-work"],
            "Cmd": [c.job],
            "Env": c.env,
            "OpenStdin": true,
            "StdinOnce": true,
            "AttachStdin": true,
            "AttachStdout": true,
            "AttachStderr": true,
            "Labels": {CANDIDATE_LABEL: c.name},
            "HostConfig": {
                "Init": true,
                "NetworkMode": "none",
                "CgroupParent": SLICE,
                "RestartPolicy": {"Name": "no"},
                "LogConfig": {"Type": "none"},
                "Mounts": [mount(c.folder, SOCKET_DIR)],
            },
        });
        self.create(c.name, &body)
    }

    /// Stops the container, keeping its files.
    pub fn stop_container(&self, id: &str) -> Result<(), AttachError> {
        let r = self.call("POST", &format!("/containers/{}/stop?t=5", validate_container_id(id)?), None)?;
        if matches!(r.status, 204 | 304 | 404) { Ok(()) } else { Err(docker_http_error(r.status, &r.body)) }
    }
}
