//! Local-socket Docker Engine API client for non-TTY container attach, logs, wait and smoke lifecycle.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::frame::{Frame, decode_frames};
use super::http::{
    CONTROL_TIMEOUT, MAX_JSON_BODY, MAX_LOG_BODY, Response, Upgraded, docker_http_error, request, upgrade_tcp,
};
use super::{AttachError, resolve_local_socket};

/// Minimal container creation parameters enforced to non-TTY, open stdin, no network and no host mounts.
#[derive(Debug, Clone)]
pub struct ContainerCreateConfig {
    pub image: String,
    pub cmd: Vec<String>,
    pub labels: BTreeMap<String, String>,
}

/// Subset of `GET /containers/{id}/json` used to validate non-TTY attach invariants, ownership and lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInspect {
    pub id: String,
    pub image_id: String,
    pub tty: bool,
    pub open_stdin: bool,
    pub stdin_once: bool,
    pub restart_count: u64,
    pub state: ContainerState,
    pub labels: BTreeMap<String, String>,
    pub mounts: Vec<ContainerMount>,
}

/// Bind or volume mount reported by `GET /containers/{id}/json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ContainerMount {
    #[serde(rename = "Source", default)]
    pub source: String,
    #[serde(rename = "Destination", default)]
    pub destination: String,
    #[serde(rename = "RW", default)]
    pub writable: bool,
}

/// Container runtime state extracted from `GET /containers/{id}/json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerState {
    pub status: String,
    pub running: bool,
    pub pid: i64,
    pub exit_code: i64,
    pub oom_killed: bool,
    pub error: String,
    pub started_at: String,
}

/// Real container termination status from `/wait?condition=not-running` and container inspect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerExit {
    pub status_code: i64,
    pub oom_killed: bool,
    pub error: Option<String>,
}

impl ContainerInspect {
    /// Verifies that the container satisfies Mork's non-TTY reconnectable attach contract.
    pub fn validate_attachable(&self) -> Result<(), AttachError> {
        if self.tty {
            return Err(AttachError::UnsupportedContainer(
                "container has Tty=true; Mork attach requires Tty=false for separate stdout/stderr".into(),
            ));
        }
        if !self.open_stdin {
            return Err(AttachError::UnsupportedContainer(
                "container has OpenStdin=false; Mork attach requires OpenStdin=true".into(),
            ));
        }
        if self.stdin_once {
            return Err(AttachError::UnsupportedContainer(
                "container has StdinOnce=true; Mork attach requires StdinOnce=false so detach keeps stdin open".into(),
            ));
        }
        Ok(())
    }
}

/// Local Unix-socket client for Docker Engine container attach and lifecycle calls.
#[derive(Debug, Clone)]
pub struct DockerClient {
    pub(super) socket: PathBuf,
    api_prefix: String,
}

impl DockerClient {
    /// Resolves the validated local Docker Unix socket and negotiates the daemon API version via `GET /_ping`.
    pub fn connect_local() -> Result<Self, AttachError> {
        let socket = resolve_local_socket()?;
        Self::from_socket(socket)
    }

    /// Connects to a specific local Unix socket path and negotiates the daemon API version via `GET /_ping`.
    pub fn from_socket(socket: PathBuf) -> Result<Self, AttachError> {
        let api_prefix = negotiate_api_prefix(&socket)?;
        Ok(Self { socket, api_prefix })
    }

    /// Returns the negotiated API version path prefix (e.g. `"/v1.48"` or `""`).
    pub fn api_prefix(&self) -> &str {
        &self.api_prefix
    }

    pub(super) fn call(&self, method: &str, target: &str, body: Option<&Value>) -> Result<Response, AttachError> {
        let bytes = body.map(|b| b.to_string().into_bytes());
        let target = self.path(target);
        request(&self.socket, method, &target, bytes.as_deref(), MAX_JSON_BODY, Some(CONTROL_TIMEOUT))
    }

    /// Returns the ID of a local image, or none, without ever pulling.
    pub fn image_id(&self, image: &str) -> Result<Option<String>, AttachError> {
        #[derive(Deserialize)]
        struct Image {
            #[serde(rename = "Id")]
            id: String,
        }
        let trimmed = image.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            return Err(AttachError::InvalidInput("image name must be non-empty without whitespace".into()));
        }
        let encoded = utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string();
        let resp = self.call("GET", &format!("/images/{encoded}/json"), None)?;
        match resp.status {
            200 => {
                let raw: Image = serde_json::from_slice(&resp.body)
                    .map_err(|e| AttachError::Protocol(format!("invalid image JSON: {e}")))?;
                Ok(Some(raw.id))
            }
            404 => Ok(None),
            status => Err(docker_http_error(status, &resp.body)),
        }
    }

    /// Checks whether a local image exists in the daemon without ever pulling.
    pub fn image_exists(&self, image: &str) -> Result<bool, AttachError> {
        Ok(self.image_id(image)?.is_some())
    }

    fn inspect_raw(&self, id: &str) -> Result<Response, AttachError> {
        self.call("GET", &format!("/containers/{}/json", validate_container_id(id)?), None)
    }

    /// Inspects a container's config, mounts and runtime state, returning `None` on 404.
    pub fn find(&self, id: &str) -> Result<Option<ContainerInspect>, AttachError> {
        let resp = self.inspect_raw(id)?;
        match resp.status {
            200 => parse_inspect(&resp.body).map(Some),
            404 => Ok(None),
            status => Err(docker_http_error(status, &resp.body)),
        }
    }

    /// Inspects a container's config and runtime state via `GET /containers/{id}/json`.
    pub fn inspect_container(&self, id: &str) -> Result<ContainerInspect, AttachError> {
        let resp = self.inspect_raw(id)?;
        if resp.status != 200 {
            return Err(docker_http_error(resp.status, &resp.body));
        }
        parse_inspect(&resp.body)
    }

    /// Creates a non-TTY, open-stdin, network-disabled, mount-free container and returns its ID.
    pub fn create_container(&self, cfg: &ContainerCreateConfig) -> Result<String, AttachError> {
        let payload = json!({
            "Image": cfg.image,
            "Cmd": cfg.cmd,
            "Tty": false,
            "OpenStdin": true,
            "StdinOnce": false,
            "AttachStdin": true,
            "AttachStdout": true,
            "AttachStderr": true,
            "NetworkDisabled": true,
            "Labels": cfg.labels,
            "HostConfig": {
                "NetworkMode": "none",
                "Binds": [],
                "AutoRemove": false,
            },
        });
        let body =
            serde_json::to_vec(&payload).map_err(|e| AttachError::Protocol(format!("serialize create body: {e}")))?;
        let resp = request(
            &self.socket,
            "POST",
            &self.path("/containers/create"),
            Some(&body),
            MAX_JSON_BODY,
            Some(CONTROL_TIMEOUT),
        )?;
        if !matches!(resp.status, 200 | 201) {
            return Err(docker_http_error(resp.status, &resp.body));
        }
        let created: RawCreate = serde_json::from_slice(&resp.body)
            .map_err(|e| AttachError::Protocol(format!("invalid create container JSON: {e}")))?;
        validate_container_id(&created.id)?;
        Ok(created.id)
    }

    /// Starts a created container via `POST /containers/{id}/start`; false when it ran already.
    pub fn start_container(&self, id: &str) -> Result<bool, AttachError> {
        let id = validate_container_id(id)?;
        let resp = request(
            &self.socket,
            "POST",
            &self.path(&format!("/containers/{id}/start")),
            None,
            MAX_JSON_BODY,
            Some(CONTROL_TIMEOUT),
        )?;
        match resp.status {
            204 => Ok(true),
            304 => Ok(false),
            status => Err(docker_http_error(status, &resp.body)),
        }
    }

    /// Opens a live hijacked attach connection (`stream=1&stdin=1&stdout=1&stderr=1`, never `logs=1`).
    pub fn attach_raw(&self, id: &str) -> Result<Upgraded, AttachError> {
        let id = validate_container_id(id)?;
        let target = self.path(&format!("/containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1"));
        upgrade_tcp(&self.socket, "POST", &target, None)
    }

    /// Fetches retained non-TTY stdout and stderr frames via `GET /containers/{id}/logs`.
    pub fn container_logs(&self, id: &str, since: Option<&str>) -> Result<Vec<Frame>, AttachError> {
        let id = validate_container_id(id)?;
        let mut target = self.path(&format!("/containers/{id}/logs?stdout=1&stderr=1"));
        if let Some(raw_since) = since {
            let encoded = encode_since(raw_since)?;
            target.push_str("&since=");
            target.push_str(&encoded);
        }
        let resp = request(&self.socket, "GET", &target, None, MAX_LOG_BODY, Some(CONTROL_TIMEOUT))?;
        if resp.status != 200 {
            return Err(docker_http_error(resp.status, &resp.body));
        }
        decode_frames(&resp.body)
    }

    /// Blocks until the container is not running via `POST /containers/{id}/wait?condition=not-running`.
    pub fn wait_container(&self, id: &str) -> Result<(i64, Option<String>), AttachError> {
        let id = validate_container_id(id)?;
        let target = self.path(&format!("/containers/{id}/wait?condition=not-running"));
        let resp = request(&self.socket, "POST", &target, None, MAX_JSON_BODY, None)?;
        if resp.status != 200 {
            return Err(docker_http_error(resp.status, &resp.body));
        }
        let wait: RawWait = serde_json::from_slice(&resp.body)
            .map_err(|e| AttachError::Protocol(format!("invalid container wait JSON: {e}")))?;
        let err = wait.error.and_then(|e| (!e.message.trim().is_empty()).then_some(e.message));
        Ok((wait.status_code, err))
    }

    /// Waits for container exit and enriches the status with `OOMKilled` and daemon error details from inspect.
    pub fn wait_exit(&self, id: &str) -> Result<ContainerExit, AttachError> {
        let (status_code, wait_err) = self.wait_container(id)?;
        match self.inspect_container(id) {
            Ok(info) => {
                let error = wait_err.or_else(|| (!info.state.error.trim().is_empty()).then_some(info.state.error));
                Ok(ContainerExit { status_code, oom_killed: info.state.oom_killed, error })
            }
            Err(AttachError::Http { status: 404, .. }) => {
                Ok(ContainerExit { status_code, oom_killed: false, error: wait_err })
            }
            Err(err) => Err(err),
        }
    }

    /// Force-removes one container and its anonymous volumes by exact ID (`DELETE /containers/{id}?force=1&v=1`);
    /// treats 404 as already removed.
    pub fn remove_container(&self, id: &str) -> Result<(), AttachError> {
        let id = validate_container_id(id)?;
        let target = self.path(&format!("/containers/{id}?force=1&v=1"));
        let resp = request(&self.socket, "DELETE", &target, None, MAX_JSON_BODY, Some(CONTROL_TIMEOUT))?;
        if matches!(resp.status, 200 | 204 | 404) { Ok(()) } else { Err(docker_http_error(resp.status, &resp.body)) }
    }

    pub(super) fn path(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.api_prefix)
    }
}

/// Validates a container ID or name so it cannot inject HTTP path segments or query parameters.
pub fn validate_container_id(id: &str) -> Result<&str, AttachError> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(AttachError::InvalidInput(format!("invalid container identifier `{id}`")));
    }
    Ok(id)
}

fn encode_since(raw: &str) -> Result<String, AttachError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AttachError::InvalidInput("invalid `--since` timestamp".into()));
    }
    let since = unix_time(trimmed).unwrap_or_else(|| trimmed.to_owned());
    Ok(utf8_percent_encode(&since, NON_ALPHANUMERIC).to_string())
}

// Docker writes times as RFC 3339 and its API takes them back only as Unix seconds, to the nanosecond.
fn unix_time(text: &str) -> Option<String> {
    let seconds = mork_core::state::names::rfc3339_ms(text)?.div_euclid(1000);
    let fraction = text.split_once('.').map_or("", |(_, rest)| rest);
    let digits: String = fraction.chars().take_while(char::is_ascii_digit).collect();
    Some(if digits.is_empty() { seconds.to_string() } else { format!("{seconds}.{digits}") })
}

fn negotiate_api_prefix(socket: &Path) -> Result<String, AttachError> {
    let resp = request(socket, "GET", "/_ping", None, MAX_JSON_BODY, Some(CONTROL_TIMEOUT))?;
    if resp.status != 200 {
        return Err(docker_http_error(resp.status, &resp.body));
    }
    let Some(version) = resp.header("api-version") else {
        return Ok(String::new());
    };
    let clean = version.trim().trim_start_matches('v');
    if !clean.is_empty() && clean.bytes().all(|b| b.is_ascii_digit() || b == b'.') && !clean.contains("..") {
        Ok(format!("/v{clean}"))
    } else {
        Ok(String::new())
    }
}

fn parse_inspect(body: &[u8]) -> Result<ContainerInspect, AttachError> {
    let raw: RawInspect = serde_json::from_slice(body)
        .map_err(|e| AttachError::Protocol(format!("invalid container inspect JSON: {e}")))?;
    Ok(ContainerInspect {
        id: raw.id,
        image_id: raw.image_id,
        tty: raw.config.tty,
        open_stdin: raw.config.open_stdin,
        stdin_once: raw.config.stdin_once,
        restart_count: raw.restart_count,
        state: ContainerState {
            status: raw.state.status,
            running: raw.state.running,
            pid: raw.state.pid,
            exit_code: raw.state.exit_code,
            oom_killed: raw.state.oom_killed,
            error: raw.state.error,
            started_at: raw.state.started_at,
        },
        labels: raw.config.labels.unwrap_or_default(),
        mounts: raw.mounts,
    })
}

#[derive(Deserialize)]
struct RawInspect {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "Image", default)]
    image_id: String,
    #[serde(rename = "RestartCount", default)]
    restart_count: u64,
    #[serde(rename = "Config", default)]
    config: RawConfig,
    #[serde(rename = "State")]
    state: RawState,
    #[serde(rename = "Mounts", default)]
    mounts: Vec<ContainerMount>,
}

#[derive(Default, Deserialize)]
struct RawConfig {
    #[serde(rename = "Tty", default)]
    tty: bool,
    #[serde(rename = "OpenStdin", default)]
    open_stdin: bool,
    #[serde(rename = "StdinOnce", default)]
    stdin_once: bool,
    #[serde(rename = "Labels", default)]
    labels: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
struct RawState {
    #[serde(rename = "Status", default)]
    status: String,
    #[serde(rename = "Running", default)]
    running: bool,
    #[serde(rename = "Pid", default)]
    pid: i64,
    #[serde(rename = "ExitCode", default)]
    exit_code: i64,
    #[serde(rename = "OOMKilled", default)]
    oom_killed: bool,
    #[serde(rename = "Error", default)]
    error: String,
    #[serde(rename = "StartedAt", default)]
    started_at: String,
}

#[derive(Deserialize)]
struct RawCreate {
    #[serde(rename = "Id")]
    id: String,
}

#[derive(Deserialize)]
struct RawWait {
    #[serde(rename = "StatusCode")]
    status_code: i64,
    #[serde(rename = "Error")]
    error: Option<RawWaitError>,
}

#[derive(Deserialize)]
struct RawWaitError {
    #[serde(rename = "Message", default)]
    message: String,
}
