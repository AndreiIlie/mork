//! A process started in a running container on the Docker Engine API: created first, so that its ID can be saved, then
//! started once.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::json;

use super::AttachError;
use super::client::{DockerClient, validate_container_id};
use super::http::{Upgraded, docker_http_error, upgrade_tcp};

/// What came of starting a detached process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started {
    Now,
    /// Docker starts one ID once: it runs or has run already, or its container stopped.
    Before,
    /// Docker's words for why it can't run.
    Refused(String),
}

#[derive(Deserialize)]
struct Created {
    #[serde(rename = "Id")]
    id: String,
}

impl DockerClient {
    /// Makes the process `argv` ready in container `container`, as the image's own user, and returns its ID.
    /// It starts in folder `cwd`, or the image's own. `attached` gives it the three streams of whoever starts it.
    pub fn create_exec(
        &self,
        container: &str,
        argv: &[String],
        env: &BTreeMap<String, String>,
        cwd: Option<&str>,
        attached: bool,
    ) -> Result<String, AttachError> {
        let env: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut body = json!({"Cmd": argv, "Env": env, "Tty": false, "AttachStdin": attached,
            "AttachStdout": attached, "AttachStderr": attached});
        if let Some(cwd) = cwd {
            body["WorkingDir"] = json!(cwd);
        }
        let r = self.call("POST", &format!("/containers/{}/exec", validate_container_id(container)?), Some(&body))?;
        if r.status != 201 {
            return Err(docker_http_error(r.status, &r.body));
        }
        let made: Created = serde_json::from_slice(&r.body)
            .map_err(|e| AttachError::Protocol(format!("Docker's exec can't be read: {e}")))?;
        validate_container_id(&made.id)?;
        Ok(made.id)
    }

    /// Starts a created process that no client holds.
    pub fn start_exec(&self, id: &str) -> Result<Started, AttachError> {
        let body = json!({"Detach": true, "Tty": false});
        let r = self.call("POST", &format!("/exec/{}/start", validate_container_id(id)?), Some(&body))?;
        match r.status {
            200 | 204 => Ok(Started::Now),
            409 => Ok(Started::Before),
            400 | 404 => Ok(Started::Refused(docker_http_error(r.status, &r.body).to_string())),
            status => Err(docker_http_error(status, &r.body)),
        }
    }

    /// Starts a created process and holds its streams.
    pub fn attach_exec(&self, id: &str) -> Result<Upgraded, AttachError> {
        let body = json!({"Detach": false, "Tty": false}).to_string();
        let target = self.path(&format!("/exec/{}/start", validate_container_id(id)?));
        upgrade_tcp(&self.socket, "POST", &target, Some(body.as_bytes()))
    }
}
