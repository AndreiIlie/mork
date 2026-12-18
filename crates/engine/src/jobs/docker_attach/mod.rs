//! Local Docker Engine attach transport over the local Unix domain socket.

pub mod client;
pub mod frame;
pub mod http;
pub mod session;
pub mod smoke;

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub use client::{ContainerCreateConfig, ContainerExit, ContainerInspect, ContainerState, DockerClient};
pub use frame::StreamKind;
pub use session::{AttachEnd, AttachEvent, AttachOptions, AttachReader, AttachSession, AttachWriter, GapReason};
pub use smoke::{DEFAULT_SMOKE_IMAGE, SmokeReport, run_smoke};

use super::{docker, launch};

/// Default local Docker daemon Unix socket path when neither `DOCKER_HOST` nor `default` context overrides it.
pub const DEFAULT_DOCKER_SOCKET: &str = "/var/run/docker.sock";

/// Errors returned by the local Docker Engine attach transport and smoke path.
#[derive(Debug)]
pub enum AttachError {
    Env(String),
    InvalidInput(String),
    Io(io::Error),
    Protocol(String),
    Http { status: u16, message: String },
    UnsupportedContainer(String),
    TruncatedFrame,
    Smoke(String),
}

impl fmt::Display for AttachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(msg)
            | Self::InvalidInput(msg)
            | Self::Protocol(msg)
            | Self::UnsupportedContainer(msg)
            | Self::Smoke(msg) => f.write_str(msg),
            Self::Io(err) => write!(f, "{err}"),
            Self::Http { status, message } => write!(f, "Docker API HTTP {status}: {message}"),
            Self::TruncatedFrame => f.write_str("Docker multiplexed stream ended mid-frame"),
        }
    }
}

impl std::error::Error for AttachError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for AttachError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Validates a `unix:///` Docker endpoint and returns its normalized local socket path.
pub fn unix_socket_path(endpoint: &str) -> Result<PathBuf, AttachError> {
    docker::validate_local_endpoint(endpoint).map_err(AttachError::Env)?;
    let rel = endpoint
        .strip_prefix("unix:///")
        .ok_or_else(|| AttachError::Env("Docker endpoint is not a local unix:/// socket".into()))?;
    Ok(PathBuf::from(format!("/{rel}")))
}

/// Validates inherited Docker environment variables for attach, refusing remote daemons and TLS overrides.
pub fn validate_attach_env(env: &[(&str, &str)]) -> Result<Option<PathBuf>, AttachError> {
    let mut socket = None;
    for &(key, value) in env {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        match key {
            "DOCKER_HOST" => {
                let path = unix_socket_path(trimmed).map_err(|_| {
                    AttachError::Env(
                        "refusing non-local DOCKER_HOST; mork container only targets a local Unix socket".into(),
                    )
                })?;
                socket = Some(path);
            }
            "DOCKER_CONTEXT" if trimmed != "default" => {
                return Err(AttachError::Env(
                    "refusing non-local DOCKER_CONTEXT; mork container only uses the default context".into(),
                ));
            }
            "DOCKER_TLS_VERIFY" => {
                return Err(AttachError::Env(
                    "refusing DOCKER_TLS_VERIFY; mork container only targets a local Docker daemon".into(),
                ));
            }
            "DOCKER_CERT_PATH" => {
                return Err(AttachError::Env(
                    "refusing DOCKER_CERT_PATH; mork container only targets a local Docker daemon".into(),
                ));
            }
            _ => {}
        }
    }
    Ok(socket)
}

/// Resolves and validates the local Docker Unix socket path from environment and the `default` context.
pub fn resolve_local_socket() -> Result<PathBuf, AttachError> {
    const KEYS: [&str; 4] = ["DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_TLS_VERIFY", "DOCKER_CERT_PATH"];
    let vars: Vec<(&str, String)> = KEYS.into_iter().filter_map(|k| std::env::var(k).ok().map(|v| (k, v))).collect();
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    if let Some(path) = validate_attach_env(&refs)? {
        return Ok(path);
    }
    inspect_default_context_socket()
}

fn inspect_default_context_socket() -> Result<PathBuf, AttachError> {
    let mut cmd = Command::new("docker");
    launch::without_git_env(&mut cmd);
    cmd.env_remove("DOCKER_HOST")
        .env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_CONTEXT", "default")
        .args(["--context", "default", "context", "inspect", "default", "--format", "{{.Endpoints.docker.Host}}"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = match cmd.output() {
        Ok(out) => out,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PathBuf::from(DEFAULT_DOCKER_SOCKET)),
        Err(e) => return Err(AttachError::Io(e)),
    };
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(AttachError::Env(format!("cannot inspect Docker `default` context: {}", err.trim())));
    }
    let endpoint = String::from_utf8_lossy(&output.stdout);
    let trimmed = endpoint.trim();
    docker::validate_context_endpoint(trimmed).map_err(AttachError::Env)?;
    if trimmed.is_empty() { Ok(PathBuf::from(DEFAULT_DOCKER_SOCKET)) } else { unix_socket_path(trimmed) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_env_accepts_local_unix_socket_and_ignores_buildx_vars() {
        assert_eq!(validate_attach_env(&[]).unwrap(), None);
        assert_eq!(
            validate_attach_env(&[
                ("DOCKER_CONTEXT", "default"),
                ("DOCKER_BUILDKIT", "0"),
                ("BUILDX_BUILDER", "other-builder"),
            ])
            .unwrap(),
            None
        );
        assert_eq!(
            validate_attach_env(&[("DOCKER_HOST", "unix:///run/user/1000/docker.sock")]).unwrap(),
            Some(PathBuf::from("/run/user/1000/docker.sock"))
        );
    }

    #[test]
    fn attach_env_refuses_remote_hosts_contexts_and_tls() {
        for pair in [
            ("DOCKER_HOST", "tcp://127.0.0.1:2375"),
            ("DOCKER_HOST", "ssh://operator@remote"),
            ("DOCKER_HOST", "https://remote.example:2376"),
            ("DOCKER_HOST", "unix:///var/run/../docker.sock"),
            ("DOCKER_HOST", "unix:///var/run/./docker.sock"),
            ("DOCKER_HOST", "unix:///var/run//docker.sock"),
            ("DOCKER_HOST", "unix:///var/run/docker sock"),
            ("DOCKER_HOST", "unix:///var/run/docker.sock/"),
            ("DOCKER_CONTEXT", "remote-prod"),
            ("DOCKER_TLS_VERIFY", "1"),
            ("DOCKER_CERT_PATH", "/etc/docker/certs"),
        ] {
            let err = validate_attach_env(&[pair]).unwrap_err().to_string();
            assert!(err.contains("refusing"), "expected refusal for {pair:?}, got {err}");
        }
    }
}
