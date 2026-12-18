//! Local Docker Engine attach transport over the local Unix domain socket.

pub mod client;
pub mod frame;
pub mod http;
pub mod session;
pub mod smoke;

use std::fmt;
use std::io;
use std::path::PathBuf;

pub use client::{ContainerCreateConfig, ContainerExit, ContainerInspect, ContainerState, DockerClient};
pub use frame::StreamKind;
pub use session::{AttachEnd, AttachEvent, AttachOptions, AttachReader, AttachSession, AttachWriter, GapReason};
pub use smoke::{DEFAULT_SMOKE_IMAGE, SmokeReport, run_smoke};

use super::docker;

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
    docker::validate_daemon_env("mork container", env).map_err(AttachError::Env)?;
    let host = env.iter().rev().find(|(k, v)| *k == "DOCKER_HOST" && !v.trim().is_empty());
    host.map(|(_, v)| unix_socket_path(v.trim())).transpose()
}

/// Resolves and validates the local Docker Unix socket path from environment and the `default` context.
pub fn resolve_local_socket() -> Result<PathBuf, AttachError> {
    let vars = docker::collect_docker_env();
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    if let Some(path) = validate_attach_env(&refs)? {
        return Ok(path);
    }
    match docker::default_context_endpoint().map_err(AttachError::Env)? {
        Some(endpoint) if !endpoint.is_empty() => unix_socket_path(&endpoint),
        _ => Ok(PathBuf::from(DEFAULT_DOCKER_SOCKET)),
    }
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
