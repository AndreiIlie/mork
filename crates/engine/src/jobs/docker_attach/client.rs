//! Local-socket Docker Engine API client for non-TTY container attach, logs, wait and smoke lifecycle.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use serde_json::json;

use super::frame::{Frame, decode_frames};
use super::http::{CONTROL_TIMEOUT, MAX_JSON_BODY, MAX_LOG_BODY, Upgraded, docker_http_error, request, upgrade_tcp};
use super::{AttachError, resolve_local_socket};

/// Minimal container creation parameters enforced to non-TTY, open stdin, no network and no host mounts.
#[derive(Debug, Clone)]
pub struct ContainerCreateConfig {
    pub image: String,
    pub cmd: Vec<String>,
    pub labels: BTreeMap<String, String>,
}

/// Subset of `GET /containers/{id}/json` used to validate non-TTY attach invariants and lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerInspect {
    pub id: String,
    pub tty: bool,
    pub open_stdin: bool,
    pub stdin_once: bool,
    pub restart_count: u64,
    pub state: ContainerState,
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
    socket: PathBuf,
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

    /// Returns the validated local Unix socket path.
    pub fn socket_path(&self) -> &Path {
        &self.socket
    }

    /// Returns the negotiated API version path prefix (e.g. `"/v1.48"` or `""`).
    pub fn api_prefix(&self) -> &str {
        &self.api_prefix
    }

    /// Checks whether a local image exists in the daemon without ever pulling.
    pub fn image_exists(&self, image: &str) -> Result<bool, AttachError> {
        let trimmed = image.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            return Err(AttachError::InvalidInput("image name must be non-empty without whitespace".into()));
        }
        let encoded = utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string();
        let resp = request(
            &self.socket,
            "GET",
            &self.path(&format!("/images/{encoded}/json")),
            None,
            MAX_JSON_BODY,
            Some(CONTROL_TIMEOUT),
        )?;
        match resp.status {
            200 => Ok(true),
            404 => Ok(false),
            status => Err(docker_http_error(status, &resp.body)),
        }
    }

    /// Inspects a container's config and runtime state via `GET /containers/{id}/json`.
    pub fn inspect_container(&self, id: &str) -> Result<ContainerInspect, AttachError> {
        let id = validate_container_id(id)?;
        let resp = request(
            &self.socket,
            "GET",
            &self.path(&format!("/containers/{id}/json")),
            None,
            MAX_JSON_BODY,
            Some(CONTROL_TIMEOUT),
        )?;
        if resp.status != 200 {
            return Err(docker_http_error(resp.status, &resp.body));
        }
        let raw: RawInspect = serde_json::from_slice(&resp.body)
            .map_err(|e| AttachError::Protocol(format!("invalid container inspect JSON: {e}")))?;
        Ok(ContainerInspect {
            id: raw.id,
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
        })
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

    /// Starts a created container via `POST /containers/{id}/start`.
    pub fn start_container(&self, id: &str) -> Result<(), AttachError> {
        let id = validate_container_id(id)?;
        let resp = request(
            &self.socket,
            "POST",
            &self.path(&format!("/containers/{id}/start")),
            None,
            MAX_JSON_BODY,
            Some(CONTROL_TIMEOUT),
        )?;
        if matches!(resp.status, 204 | 304) { Ok(()) } else { Err(docker_http_error(resp.status, &resp.body)) }
    }

    /// Opens a live hijacked attach connection (`stream=1&stdin=1&stdout=1&stderr=1`, never `logs=1`).
    pub fn attach_raw(&self, id: &str) -> Result<Upgraded, AttachError> {
        let id = validate_container_id(id)?;
        let target = self.path(&format!("/containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1"));
        upgrade_tcp(&self.socket, "POST", &target)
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

    /// Removes one container by exact ID (`DELETE /containers/{id}?force=1|0`); treats 404 as already removed.
    pub fn remove_container(&self, id: &str, force: bool) -> Result<(), AttachError> {
        let id = validate_container_id(id)?;
        let target = self.path(&format!("/containers/{id}?force={}", usize::from(force)));
        let resp = request(&self.socket, "DELETE", &target, None, MAX_JSON_BODY, Some(CONTROL_TIMEOUT))?;
        if matches!(resp.status, 200 | 204 | 404) { Ok(()) } else { Err(docker_http_error(resp.status, &resp.body)) }
    }

    fn path(&self, suffix: &str) -> String {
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
    Ok(utf8_percent_encode(trimmed, NON_ALPHANUMERIC).to_string())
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

#[derive(Deserialize)]
struct RawInspect {
    #[serde(rename = "Id", default)]
    id: String,
    #[serde(rename = "RestartCount", default)]
    restart_count: u64,
    #[serde(rename = "Config")]
    config: RawConfig,
    #[serde(rename = "State")]
    state: RawState,
}

#[derive(Deserialize)]
struct RawConfig {
    #[serde(rename = "Tty", default)]
    tty: bool,
    #[serde(rename = "OpenStdin", default)]
    open_stdin: bool,
    #[serde(rename = "StdinOnce", default)]
    stdin_once: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_id_validation_rejects_path_and_query_injection() {
        assert_eq!(validate_container_id("abc123_def.1-2").unwrap(), "abc123_def.1-2");
        for bad in ["", ".", "..", "../other", "a/b", "id?force=1", "id#frag", "bad id", "bad\r\nid"] {
            assert!(validate_container_id(bad).is_err(), "expected rejection for {bad:?}");
        }
    }

    #[test]
    fn inspect_enforces_non_tty_open_stdin_and_stdin_once_false() {
        let base = ContainerInspect {
            id: "cid".into(),
            tty: false,
            open_stdin: true,
            stdin_once: false,
            restart_count: 0,
            state: ContainerState {
                status: "running".into(),
                running: true,
                pid: 42,
                exit_code: 0,
                oom_killed: false,
                error: String::new(),
                started_at: String::new(),
            },
        };
        assert!(base.validate_attachable().is_ok());

        let mut tty = base.clone();
        tty.tty = true;
        assert!(matches!(tty.validate_attachable(), Err(AttachError::UnsupportedContainer(_))));

        let mut closed_stdin = base.clone();
        closed_stdin.open_stdin = false;
        assert!(matches!(closed_stdin.validate_attachable(), Err(AttachError::UnsupportedContainer(_))));

        let mut stdin_once = base;
        stdin_once.stdin_once = true;
        assert!(matches!(stdin_once.validate_attachable(), Err(AttachError::UnsupportedContainer(_))));
    }
}
