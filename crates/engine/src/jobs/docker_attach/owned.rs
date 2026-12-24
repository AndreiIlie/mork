//! A seat's own container on the Docker Engine API: created with its two read-only mounts under the agents' cgroup,
//! compared with what was recorded of it, and stopped.

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AttachError;
use super::client::{DockerClient, validate_container_id};
use super::http::{CONTROL_TIMEOUT, MAX_JSON_BODY, Response, docker_http_error, request};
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

/// What Docker says of a container.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Found {
    #[serde(rename = "Id")]
    pub id: String,
    #[serde(rename = "Image", default)]
    pub image_id: String,
    #[serde(rename = "State")]
    pub state: State,
    #[serde(rename = "Config", default)]
    config: Config,
    #[serde(rename = "Mounts", default)]
    mounts: Vec<Mount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct State {
    #[serde(rename = "Running", default)]
    pub running: bool,
    #[serde(rename = "Pid", default)]
    pub pid: i32,
    #[serde(rename = "ExitCode", default)]
    pub exit_code: i64,
    #[serde(rename = "Error", default)]
    pub error: String,
    #[serde(rename = "StartedAt", default)]
    pub started_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
struct Config {
    #[serde(rename = "Labels", default)]
    labels: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Mount {
    #[serde(rename = "Source", default)]
    source: String,
    #[serde(rename = "Destination", default)]
    destination: String,
    #[serde(rename = "RW", default)]
    writable: bool,
}

impl Found {
    /// Whether it is the container Mork made as `name` with its sockets in `sockets`, by more than its name.
    pub fn is(&self, name: &str, sockets: &str) -> bool {
        self.config.labels.as_ref().and_then(|l| l.get(LABEL)).is_some_and(|l| l == name)
            && self.mounts.iter().any(|m| m.destination == SOCKET_DIR && m.source == sockets && !m.writable)
    }
}

fn mount(source: &str, target: &str) -> Value {
    json!({"Type": "bind", "Source": source, "Target": target, "ReadOnly": true})
}

fn parsed<T: serde::de::DeserializeOwned>(r: &Response, what: &str) -> Result<T, AttachError> {
    serde_json::from_slice(&r.body).map_err(|e| AttachError::Protocol(format!("Docker's {what} can't be read: {e}")))
}

impl DockerClient {
    pub(super) fn call(&self, method: &str, target: &str, body: Option<&Value>) -> Result<Response, AttachError> {
        let bytes = body.map(|b| b.to_string().into_bytes());
        let target = self.path(target);
        request(&self.socket, method, &target, bytes.as_deref(), MAX_JSON_BODY, Some(CONTROL_TIMEOUT))
    }

    /// The ID of a local image, or none: it is never pulled.
    pub fn image_id(&self, image: &str) -> Result<Option<String>, AttachError> {
        #[derive(Deserialize)]
        struct Image {
            #[serde(rename = "Id")]
            id: String,
        }
        let r = self.call("GET", &format!("/images/{}/json", utf8_percent_encode(image, NON_ALPHANUMERIC)), None)?;
        match r.status {
            200 => Ok(Some(parsed::<Image>(&r, "image")?.id)),
            404 => Ok(None),
            status => Err(docker_http_error(status, &r.body)),
        }
    }

    /// The container of this ID or name, or none.
    pub fn find(&self, id: &str) -> Result<Option<Found>, AttachError> {
        let r = self.call("GET", &format!("/containers/{}/json", validate_container_id(id)?), None)?;
        match r.status {
            200 => parsed(&r, "container").map(Some),
            404 => Ok(None),
            status => Err(docker_http_error(status, &r.body)),
        }
    }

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
