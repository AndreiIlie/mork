//! Local-only Docker preflight and image builds, refusing remote contexts and builders.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use super::launch;
use crate::files;

/// The validated local Docker target: either the `default` context or an explicit `unix:///` socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTarget {
    DefaultContext,
    UnixSocket,
}

/// The immutable image ID and derived local tag produced by a successful build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltImage {
    pub image_id: String,
    pub tag: String,
}

/// Validates inherited Docker/Buildx environment variables, refusing remote daemons or builders.
pub fn validate_local_env(env: &[(&str, &str)]) -> Result<LocalTarget, String> {
    let target = validate_daemon_env("mork image build", env)?;
    for &(key, value) in env {
        let trimmed = value.trim();
        match key {
            "BUILDX_BUILDER" if !trimmed.is_empty() && trimmed != "default" => {
                return Err("refusing non-local BUILDX_BUILDER; mork image build only uses the default builder".into());
            }
            "DOCKER_BUILDKIT" if trimmed == "0" || trimmed.eq_ignore_ascii_case("false") => {
                return Err(
                    "refusing DOCKER_BUILDKIT=0; mork image build requires BuildKit on the local builder".into()
                );
            }
            _ => {}
        }
    }
    Ok(target)
}

/// Validates the daemon variables every local-only command shares, naming `command` in refusals; ignores Buildx.
pub fn validate_daemon_env(command: &str, env: &[(&str, &str)]) -> Result<LocalTarget, String> {
    let mut target = LocalTarget::DefaultContext;
    for &(key, value) in env {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        match key {
            "DOCKER_HOST" => {
                validate_local_endpoint(trimmed).map_err(|_| {
                    format!("refusing non-local DOCKER_HOST; {command} only targets a local Unix socket")
                })?;
                target = LocalTarget::UnixSocket;
            }
            "DOCKER_CONTEXT" if trimmed != "default" => {
                return Err(format!("refusing non-local DOCKER_CONTEXT; {command} only uses the default context"));
            }
            "DOCKER_TLS_VERIFY" | "DOCKER_CERT_PATH" => {
                return Err(format!("refusing {key}; {command} only targets a local Docker daemon"));
            }
            _ => {}
        }
    }
    Ok(target)
}

/// Validates that a Docker endpoint string points to a local Unix domain socket (`unix:///...`).
pub fn validate_local_endpoint(endpoint: &str) -> Result<(), String> {
    let Some(path) = endpoint.strip_prefix("unix:///") else {
        return Err("Docker endpoint is not a local unix:/// socket".into());
    };
    if path.chars().any(|c| c.is_ascii_whitespace()) || !crate::images::recipe::has_normalized_segments(path) {
        return Err("Docker unix:/// socket path is invalid".into());
    }
    Ok(())
}

/// Validates the `default` context's endpoint: empty (compiled-in local socket) or `unix:///...`.
pub fn validate_context_endpoint(endpoint: &str) -> Result<(), String> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    validate_local_endpoint(trimmed).map_err(|_| "refusing non-local endpoint on Docker `default` context".to_owned())
}

/// Validates `docker buildx inspect default` output to ensure the `docker` driver targets a local daemon.
pub fn validate_local_builder_inspect(stdout: &str) -> Result<(), String> {
    let mut driver = None;
    let mut saw_endpoint = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("Driver:") {
            driver = Some(value.trim());
        } else if let Some(value) = trimmed.strip_prefix("Endpoint:") {
            let endpoint = value.trim();
            saw_endpoint = true;
            if endpoint != "default" && validate_local_endpoint(endpoint).is_err() {
                return Err("refusing non-local endpoint on Docker `default` builder".into());
            }
        }
    }
    if driver != Some("docker") {
        return Err("refusing non-local Docker builder; expected `default` builder with `docker` driver".into());
    }
    if !saw_endpoint {
        return Err("cannot verify Docker `default` builder endpoint".into());
    }
    Ok(())
}

/// Parses and normalizes a Docker `--iidfile` digest (`sha256:<64 hex>`).
pub fn parse_image_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let Some(hex) = trimmed.strip_prefix("sha256:") else {
        return Err("docker build produced an invalid image ID".into());
    };
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("docker build produced a malformed sha256 image ID".into());
    }
    Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
}

/// Extracts and validates `containerimage.digest` from a Buildx `--metadata-file` JSON payload.
pub fn parse_metadata_digest(raw: &str) -> Result<Option<String>, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("docker build produced invalid metadata JSON: {e}"))?;
    let Some(digest) = value.get("containerimage.digest").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    if digest.trim().is_empty() {
        return Ok(None);
    }
    parse_image_id(digest).map(Some)
}

/// Resolves candidate local image IDs in preference order: Buildx `containerimage.digest` (containerd
/// store), then `--iidfile` config digest (classic store), deduplicated.
pub fn candidate_image_ids(metadata_raw: Option<&str>, iid_raw: &str) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    if let Some(meta) = metadata_raw
        && let Some(digest) = parse_metadata_digest(meta)?
    {
        ids.push(digest);
    }
    let iid = parse_image_id(iid_raw)?;
    if !ids.contains(&iid) {
        ids.push(iid);
    }
    Ok(ids)
}

/// Derives an immutable local tag `mork-agent-<project>:<id16>` from the built image ID.
pub fn tag_for_image_id(project: &str, image_id: &str) -> Result<String, String> {
    let id = parse_image_id(image_id)?;
    Ok(format!("mork-agent-{}:{}", project.to_ascii_lowercase(), &id[7..23]))
}

/// Formats a spawn failure when launching `docker`.
pub fn format_spawn_error(kind: io::ErrorKind, err: &str) -> String {
    if kind == io::ErrorKind::NotFound {
        "docker is not installed or not on PATH".into()
    } else {
        format!("cannot start docker: {err}")
    }
}

/// Formats a daemon reachability failure from `docker version`.
pub fn format_daemon_error(code: Option<i32>, stderr: &str, stdout: &str) -> String {
    let detail = stderr.trim();
    let detail = if detail.is_empty() { stdout.trim() } else { detail };
    if !detail.is_empty() {
        format!("cannot reach the local Docker daemon: {detail}")
    } else if let Some(c) = code {
        format!("cannot reach the local Docker daemon (exit {c})")
    } else {
        "cannot reach the local Docker daemon".into()
    }
}

/// Formats a non-zero exit from `docker buildx build`.
pub fn format_build_error(code: Option<i32>) -> String {
    match code {
        Some(c) => format!("docker build failed (exit {c})"),
        None => "docker build terminated by signal".into(),
    }
}

/// Verifies local-only environment variables, local daemon reachability and local `default` builder.
pub fn check_local_daemon() -> Result<LocalTarget, String> {
    let vars = collect_docker_env();
    let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let target = validate_local_env(&refs)?;

    let version = run_capture(target, &["version", "--format", "{{.Server.Version}}"])?;
    if !version.status.success() {
        let err = String::from_utf8_lossy(&version.stderr);
        let out = String::from_utf8_lossy(&version.stdout);
        return Err(format_daemon_error(version.status.code(), &err, &out));
    }

    if target == LocalTarget::DefaultContext {
        default_context_endpoint()?;
    }

    let inspect = run_capture(target, &["buildx", "inspect", "default"])?;
    if !inspect.status.success() {
        let err = String::from_utf8_lossy(&inspect.stderr);
        return Err(format!("cannot inspect local Docker `default` builder: {}", err.trim()));
    }
    validate_local_builder_inspect(&String::from_utf8_lossy(&inspect.stdout))?;
    Ok(target)
}

/// Builds the staged context locally with Buildx `default`, resolves the immutable image ID and tags it.
pub fn build_and_tag(
    target: LocalTarget,
    context_dir: &Path,
    metadata_file: &Path,
    iid_file: &Path,
    project: &str,
) -> Result<BuiltImage, String> {
    let mut cmd = docker_command(target);
    cmd.args(build_args(context_dir, metadata_file, iid_file))
        .current_dir(context_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = cmd.spawn().map_err(|e| format_spawn_error(e.kind(), &e.to_string()))?;
    if let Some(stdout) = child.stdout.take() {
        forward_to_stderr(stdout);
    }
    let status = child.wait().map_err(|e| format!("failed waiting for docker build: {e}"))?;
    if !status.success() {
        return Err(format_build_error(status.code()));
    }

    let metadata_raw = read_optional_regular_text(metadata_file)?;
    let iid_raw = read_regular_text(iid_file, "built image ID")?;
    let candidates = candidate_image_ids(metadata_raw.as_deref(), &iid_raw)?;
    tag_first_addressable(target, &candidates, project)
}

fn tag_first_addressable(target: LocalTarget, candidates: &[String], project: &str) -> Result<BuiltImage, String> {
    let mut last_err = String::new();
    for image_id in candidates {
        let tag = tag_for_image_id(project, image_id)?;
        let tagged = run_capture(target, &["image", "tag", image_id, &tag])?;
        if tagged.status.success() {
            return Ok(BuiltImage { image_id: image_id.clone(), tag });
        }
        last_err = String::from_utf8_lossy(&tagged.stderr).trim().to_owned();
    }
    Err(format!("cannot tag built image: {last_err}"))
}

/// Reads the `default` context's validated endpoint, empty for the compiled-in socket; `None` when docker is absent.
pub fn default_context_endpoint() -> Result<Option<String>, String> {
    let args = ["context", "inspect", "default", "--format", "{{.Endpoints.docker.Host}}"];
    let ctx = match docker_command(LocalTarget::DefaultContext).args(args).output() {
        Ok(out) => out,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format_spawn_error(e.kind(), &e.to_string())),
    };
    if !ctx.status.success() {
        let err = String::from_utf8_lossy(&ctx.stderr);
        return Err(format!("cannot inspect Docker `default` context: {}", err.trim()));
    }
    let endpoint = String::from_utf8_lossy(&ctx.stdout).trim().to_owned();
    validate_context_endpoint(&endpoint)?;
    Ok(Some(endpoint))
}

/// Collects the inherited Docker and Buildx variables the local-only validators read.
pub fn collect_docker_env() -> Vec<(&'static str, String)> {
    const KEYS: [&str; 6] =
        ["DOCKER_HOST", "DOCKER_CONTEXT", "BUILDX_BUILDER", "DOCKER_TLS_VERIFY", "DOCKER_CERT_PATH", "DOCKER_BUILDKIT"];
    KEYS.into_iter().filter_map(|k| std::env::var(k).ok().map(|v| (k, v))).collect()
}

fn build_args(context_dir: &Path, metadata_file: &Path, iid_file: &Path) -> Vec<std::ffi::OsString> {
    let meta_arg = sibling_relative(context_dir, metadata_file);
    let iid_arg = sibling_relative(context_dir, iid_file);
    vec![
        "buildx".into(),
        "build".into(),
        "--builder".into(),
        "default".into(),
        "--load".into(),
        "--provenance=false".into(),
        "--metadata-file".into(),
        meta_arg,
        "--iidfile".into(),
        iid_arg,
        "-f".into(),
        "Dockerfile".into(),
        ".".into(),
    ]
}

// Expresses a file beside `context_dir` as `../<name>` so host temp paths stay out of docker argv.
fn sibling_relative(context_dir: &Path, file: &Path) -> std::ffi::OsString {
    if let (Some(ctx_parent), Some(file_parent), Some(name)) = (context_dir.parent(), file.parent(), file.file_name())
        && ctx_parent == file_parent
    {
        return Path::new("..").join(name).into_os_string();
    }
    file.as_os_str().to_os_string()
}

fn docker_command(target: LocalTarget) -> Command {
    let mut cmd = Command::new("docker");
    launch::without_git_env(&mut cmd);
    cmd.env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env("DOCKER_BUILDKIT", "1")
        .env("BUILDX_BUILDER", "default")
        .stdin(Stdio::null());
    match target {
        LocalTarget::DefaultContext => {
            cmd.env_remove("DOCKER_HOST").env("DOCKER_CONTEXT", "default").args(["--context", "default"]);
        }
        LocalTarget::UnixSocket => {
            cmd.env_remove("DOCKER_CONTEXT");
        }
    }
    cmd
}

fn run_capture(target: LocalTarget, args: &[&str]) -> Result<std::process::Output, String> {
    docker_command(target)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format_spawn_error(e.kind(), &e.to_string()))
}

fn forward_to_stderr(mut reader: impl Read) {
    let mut stderr = io::stderr();
    let mut buf = [0u8; 8192];
    while let Ok(n @ 1..) = reader.read(&mut buf) {
        let _ = stderr.write_all(&buf[..n]);
    }
    let _ = stderr.flush();
}

fn read_regular_text(path: &Path, label: &str) -> Result<String, String> {
    let mut file = mork_sys::open_no_follow(path)
        .and_then(files::require_regular)
        .map_err(|e| format!("cannot read {label}: {e}"))?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| format!("cannot read {label}: {e}"))?;
    Ok(text)
}

fn read_optional_regular_text(path: &Path) -> Result<Option<String>, String> {
    match mork_sys::open_no_follow(path) {
        Ok(file) => {
            let mut file = files::require_regular(file).map_err(|e| format!("cannot read build metadata: {e}"))?;
            let mut text = String::new();
            file.read_to_string(&mut text).map_err(|e| format!("cannot read build metadata: {e}"))?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read build metadata: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_validation_accepts_default_and_local_unix_socket() {
        assert_eq!(validate_local_env(&[]).unwrap(), LocalTarget::DefaultContext);
        assert_eq!(
            validate_local_env(&[("DOCKER_CONTEXT", "default"), ("BUILDX_BUILDER", "default")]).unwrap(),
            LocalTarget::DefaultContext
        );
        assert_eq!(
            validate_local_env(&[("DOCKER_HOST", "unix:///run/user/1000/docker.sock")]).unwrap(),
            LocalTarget::UnixSocket
        );
    }

    #[test]
    fn env_validation_refuses_remote_targets_and_legacy_override() {
        for pair in [
            ("DOCKER_HOST", "tcp://10.0.0.1:2375"),
            ("DOCKER_HOST", "ssh://operator@remote"),
            ("DOCKER_HOST", "https://remote.example:2376"),
            ("DOCKER_HOST", "unix:///var/run/../docker.sock"),
            ("DOCKER_HOST", "unix:///var/run/./docker.sock"),
            ("DOCKER_HOST", "unix:///var/run//docker.sock"),
            ("DOCKER_CONTEXT", "prod-remote"),
            ("BUILDX_BUILDER", "cloud-builder"),
            ("DOCKER_TLS_VERIFY", "1"),
            ("DOCKER_CERT_PATH", "/etc/docker/certs"),
            ("DOCKER_BUILDKIT", "0"),
            ("DOCKER_BUILDKIT", "false"),
        ] {
            let err = validate_local_env(&[pair]).unwrap_err();
            assert!(err.contains("refusing"), "expected refusal for {pair:?}, got {err}");
        }
    }

    #[test]
    fn context_endpoint_and_builder_inspect_refuse_remote() {
        assert!(validate_context_endpoint("").is_ok());
        assert!(validate_context_endpoint("unix:///var/run/docker.sock\n").is_ok());
        assert!(validate_context_endpoint("ssh://remote-host").is_err());
        assert!(validate_context_endpoint("tcp://127.0.0.1:2375").is_err());

        let local_builder = "Name:   default\nDriver: docker\n\nNodes:\nName:      default\nEndpoint:  default\n";
        assert!(validate_local_builder_inspect(local_builder).is_ok());

        let rootless_builder = "Name:   default\nDriver: docker\n\nNodes:\nName:      default\nEndpoint:  unix:///run/user/1000/docker.sock\n";
        assert!(validate_local_builder_inspect(rootless_builder).is_ok());

        let remote_driver =
            "Name:   default\nDriver: remote\n\nNodes:\nName:      node0\nEndpoint:  tcp://10.0.0.1:1234\n";
        assert!(validate_local_builder_inspect(remote_driver).is_err());

        let container_driver =
            "Name:   default\nDriver: docker-container\n\nNodes:\nName: default0\nEndpoint: default\n";
        assert!(validate_local_builder_inspect(container_driver).is_err());

        let remote_endpoint = "Name:   default\nDriver: docker\n\nNodes:\nName:      default\nEndpoint:  ssh://prod\n";
        assert!(validate_local_builder_inspect(remote_endpoint).is_err());

        assert!(validate_local_builder_inspect("Name: default\nDriver: docker\n").is_err());
    }

    #[test]
    fn image_id_and_tag_derivation_stay_immutable() {
        let id = "sha256:0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(parse_image_id(&format!("  {id}\n")).unwrap(), id.to_ascii_lowercase());
        assert_eq!(tag_for_image_id("Shop", id).unwrap(), "mork-agent-shop:0123456789abcdef");

        let other_id = "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
        assert_ne!(tag_for_image_id("Shop", id).unwrap(), tag_for_image_id("Shop", other_id).unwrap());

        assert!(parse_image_id("sha256:short").is_err());
        assert!(parse_image_id("md5:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef").is_err());
    }

    #[test]
    fn error_formatting_is_plain_and_specific() {
        assert_eq!(
            format_spawn_error(io::ErrorKind::NotFound, "no such file"),
            "docker is not installed or not on PATH"
        );
        assert!(format_daemon_error(Some(1), "permission denied\n", "").contains("permission denied"));
        assert_eq!(format_daemon_error(Some(1), "", ""), "cannot reach the local Docker daemon (exit 1)");
        assert_eq!(format_build_error(Some(2)), "docker build failed (exit 2)");
        assert_eq!(format_build_error(None), "docker build terminated by signal");
    }

    #[test]
    fn docker_command_pins_local_context_and_default_builder() {
        let cmd = docker_command(LocalTarget::DefaultContext);
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, vec!["--context", "default"]);
        let envs: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|s| s.to_string_lossy().into_owned())))
            .collect();
        assert_eq!(envs.get("DOCKER_CONTEXT").cloned(), Some(Some("default".into())));
        assert_eq!(envs.get("BUILDX_BUILDER").cloned(), Some(Some("default".into())));
        assert_eq!(envs.get("DOCKER_BUILDKIT").cloned(), Some(Some("1".into())));
        assert_eq!(envs.get("DOCKER_HOST").cloned(), Some(None));
        assert_eq!(envs.get("DOCKER_TLS_VERIFY").cloned(), Some(None));
        assert_eq!(envs.get("DOCKER_CERT_PATH").cloned(), Some(None));

        let unix = docker_command(LocalTarget::UnixSocket);
        assert!(unix.get_args().next().is_none());
        let unix_envs: std::collections::BTreeMap<_, _> = unix
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|s| s.to_string_lossy().into_owned())))
            .collect();
        assert_eq!(unix_envs.get("DOCKER_CONTEXT").cloned(), Some(None));
        assert_eq!(unix_envs.get("BUILDX_BUILDER").cloned(), Some(Some("default".into())));
        assert!(!unix_envs.contains_key("DOCKER_HOST"));

        let bargs: Vec<String> = build_args(
            Path::new("/tmp/stage/context"),
            Path::new("/tmp/stage/meta.json"),
            Path::new("/tmp/stage/out.id"),
        )
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
        assert!(bargs.windows(2).any(|w| w == ["--builder", "default"]));
        assert!(bargs.contains(&"--load".to_owned()));
        assert!(bargs.contains(&"--provenance=false".to_owned()));
        assert!(bargs.windows(2).any(|w| w == ["--metadata-file", "../meta.json"]));
        assert!(bargs.windows(2).any(|w| w == ["--iidfile", "../out.id"]));
        assert!(!bargs.contains(&"--push".to_owned()));
    }

    #[test]
    fn metadata_digest_takes_precedence_with_iid_fallback() {
        let digest = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let config = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let meta = format!(r#"{{"containerimage.digest":"{digest}"}}"#);
        assert_eq!(parse_metadata_digest(&meta).unwrap(), Some(digest.into()));
        assert_eq!(candidate_image_ids(Some(&meta), config).unwrap(), vec![digest, config]);
        assert_eq!(candidate_image_ids(Some(&meta), digest).unwrap(), vec![digest]);
        assert_eq!(candidate_image_ids(Some("{}"), config).unwrap(), vec![config]);
        assert_eq!(candidate_image_ids(None, config).unwrap(), vec![config]);
        assert!(parse_metadata_digest("not json").is_err());
        assert!(parse_metadata_digest(r#"{"containerimage.digest":"bad"}"#).is_err());
    }
}
