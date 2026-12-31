//! What the containers of Mork's seats need of the host: the user's own rootless Docker, and its one memory limit.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::client::DockerClient;
use super::{AttachError, validate_attach_env};
use crate::jobs::docker;

/// The systemd slice every seat's container is made in: its owner limits it, Mork only reads the limit.
pub const SLICE: &str = "agents.slice";
/// The memory all of them share before the kernel slows them down: 16 GiB.
pub const MEMORY_HIGH: &str = "17179869184";

const CGROUPS: &str = "/sys/fs/cgroup";

/// The user's own Docker: a local `DOCKER_HOST`, else the rootless socket in its runtime folder.
pub fn socket() -> Result<PathBuf, String> {
    let vars = docker::collect_docker_env();
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    if let Some(path) = validate_attach_env(&refs).map_err(|e| e.to_string())? {
        return Ok(path);
    }
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| Path::new(d).is_absolute());
    let run = run.ok_or("rootless Docker can't be found: neither XDG_RUNTIME_DIR nor DOCKER_HOST is set")?;
    Ok(Path::new(&run).join("docker.sock"))
}

#[derive(Deserialize)]
struct Info {
    #[serde(rename = "SecurityOptions", default)]
    security: Option<Vec<String>>,
    #[serde(rename = "CgroupDriver", default)]
    driver: String,
    #[serde(rename = "CgroupVersion", default)]
    version: String,
}

/// Refuses a Docker that isn't rootless, on cgroup 2 and under systemd; the inner error names what is missing.
pub fn check(docker: &DockerClient) -> Result<Result<(), String>, AttachError> {
    let r = docker.call("GET", "/info", None)?;
    if r.status != 200 {
        return Err(super::http::docker_http_error(r.status, &r.body));
    }
    let info: Info = serde_json::from_slice(&r.body)
        .map_err(|e| AttachError::Protocol(format!("Docker's info can't be read: {e}")))?;
    let rootless = info.security.unwrap_or_default().iter().any(|o| o.split(',').any(|p| p == "name=rootless"));
    Ok(if !rootless {
        Err("this Docker isn't rootless, and containers run only on a rootless one".into())
    } else if info.version != "2" || info.driver != "systemd" {
        Err(format!(
            "Docker uses cgroup {} with the {} driver, and the shared memory limit needs cgroup 2 with systemd",
            info.version, info.driver
        ))
    } else {
        Ok(())
    })
}

/// Whether process `pid` runs in container `id`.
pub fn within(pid: i32, id: &str) -> std::io::Result<bool> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
    let scope = format!("docker-{id}.scope");
    Ok(text.lines().filter_map(|l| l.strip_prefix("0::")).any(|path| path.split('/').any(|part| part == scope)))
}

/// Checks that container `id`, whose first process is `pid`, runs in [`SLICE`] under its limit: the outer error is that
/// it couldn't be read, the inner one what is wrong with it.
pub fn limited(pid: i32, id: &str) -> Result<Result<(), String>, String> {
    let file = format!("/proc/{pid}/cgroup");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
    let path = text.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or_default();
    let parent = path.strip_suffix(&format!("/docker-{id}.scope")).filter(|p| p.ends_with(&format!("/{SLICE}")));
    let Some(parent) = parent else {
        return Ok(Err(format!("the container runs in the cgroup `{path}`, not in {SLICE}")));
    };
    let file = format!("{CGROUPS}{parent}/memory.high");
    let high = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
    if high.trim() == MEMORY_HIGH {
        return Ok(Ok(()));
    }
    Ok(Err(format!("{SLICE} has memory.high {}, not {MEMORY_HIGH}: set MemoryHigh=16G on it", high.trim())))
}
