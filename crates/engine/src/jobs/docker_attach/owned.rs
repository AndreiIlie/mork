//! A seat's own container on the Docker Engine API: created with its two read-only mounts under the agents' cgroup,
//! compared with what was recorded of it, and stopped.

use serde_json::{Value, json};

use super::AttachError;
use super::client::{ContainerInspect, DockerClient, validate_container_id};
use super::http::docker_http_error;
use super::rootless::SLICE;

/// The label holding the container's name in Mork's state.
pub const LABEL: &str = "mork.container";
/// Where the seat's socket folder is mounted.
pub const SOCKET_DIR: &str = "/run/mork";
/// Where the container's copy of the build is mounted.
pub const BINARY: &str = "/usr/local/bin/mork";

/// What a new container is made of.
#[derive(Debug, Clone, Copy)]
pub struct Spec<'a> {
    pub name: &'a str,
    pub agent: &'a str,
    pub image_id: &'a str,
    /// The host folder mounted at [`SOCKET_DIR`], and the build mounted at [`BINARY`].
    pub sockets: &'a str,
    pub binary: &'a str,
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
    /// Creates the container, not started: no network, no restart, the host's folders read-only.
    pub fn create_owned(&self, s: Spec<'_>) -> Result<(), AttachError> {
        let body = json!({
            "Image": s.image_id,
            "Entrypoint": [BINARY, "container-idle"],
            "Cmd": [],
            "Labels": {LABEL: s.name, "mork.agent": s.agent},
            "HostConfig": {
                "Init": true,
                "NetworkMode": "none",
                "CgroupParent": SLICE,
                "RestartPolicy": {"Name": "no"},
                "LogConfig": {"Type": "json-file", "Config": {"max-size": "1m", "max-file": "1"}},
                "Mounts": [mount(s.sockets, SOCKET_DIR), mount(s.binary, BINARY)],
            },
        });
        let r =
            self.call("POST", &format!("/containers/create?name={}", validate_container_id(s.name)?), Some(&body))?;
        if matches!(r.status, 200 | 201) { Ok(()) } else { Err(docker_http_error(r.status, &r.body)) }
    }

    /// Stops the container, keeping its files.
    pub fn stop_container(&self, id: &str) -> Result<(), AttachError> {
        let r = self.call("POST", &format!("/containers/{}/stop?t=5", validate_container_id(id)?), None)?;
        if matches!(r.status, 204 | 304 | 404) { Ok(()) } else { Err(docker_http_error(r.status, &r.body)) }
    }
}
