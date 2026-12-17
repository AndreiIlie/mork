//! A snapshot's key: the committed install inputs, the command, and the node and npm that would run it.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use mork_types::config::NpmCi;
use mork_types::review::Contents;
use serde_json::Value;

pub const PACKAGE: &str = "package.json";
pub const LOCK: &str = "package-lock.json";
const SHRINKWRAP: &str = "npm-shrinkwrap.json";
const NPMRC: &str = ".npmrc";

/// Each keyed path's git mode and blob (`100644 <blob>`), or none where the commit has no such file.
pub type Files = BTreeMap<String, Option<String>>;

/// The table's key that can't be used and why, if any: only `npm ci` on files inside the repository is reused, and
/// `install` stays what runs without a snapshot.
pub fn refused(cfg: &NpmCi, install: bool) -> Option<(&'static str, String)> {
    let mut words = cfg.command.split_whitespace();
    let inside = |p: &String| {
        let parts = || Path::new(p).components();
        !p.is_empty() && parts().all(|c| matches!(c, std::path::Component::Normal(_))) && !p.ends_with('/')
    };
    if (words.next(), words.next()) != (Some("npm"), Some("ci")) {
        Some(("command", "`npm_ci.command` must begin with `npm ci`".into()))
    } else if let Some(bad) = cfg.inputs.iter().find(|p| !inside(p)) {
        Some(("inputs", format!("`npm_ci.inputs` entry `{bad}` must be a relative file path with no `.` or `..` part")))
    } else if cfg.after.trim().is_empty() {
        Some(("after", "`npm_ci.after` must not be empty".into()))
    } else if cfg.keep == 0 {
        Some(("keep", "`npm_ci.keep` must be at least 1".into()))
    } else if !install {
        Some(("command", "`npm_ci` needs the project's `install`, which runs when no snapshot can be used".into()))
    } else {
        None
    }
}

/// Every path read at the commit: the fixed ones, then the project's declared `inputs`.
pub fn paths(cfg: &NpmCi) -> Vec<String> {
    let fixed = [PACKAGE, LOCK, SHRINKWRAP, NPMRC].map(str::to_owned);
    fixed.into_iter().chain(cfg.inputs.iter().cloned()).collect()
}

/// The keyed files of a commit's `contents`, or why the commit can have no snapshot.
pub fn files(contents: &Contents) -> Result<Files, String> {
    let mut out = Files::new();
    for (path, entry) in contents {
        let (mode, _) = entry.split_once(' ').unwrap_or((entry, ""));
        let present = match mode {
            "100644" | "100755" => true,
            m if m.bytes().all(|b| b == b'0') => false,
            _ => return Err(format!("{path} is no regular file")),
        };
        // Kept as an absent keyed file, so a checkout that has one untracked is no match either.
        if path == SHRINKWRAP && present {
            return Err(format!("{SHRINKWRAP} is committed"));
        }
        if !present && (path == PACKAGE || path == LOCK) {
            return Err(format!("{path} is not committed"));
        }
        out.insert(path.clone(), present.then(|| entry.clone()));
    }
    Ok(out)
}

/// The blob of a keyed file's entry.
pub fn blob(entry: &str) -> &str {
    entry.split_once(' ').map_or(entry, |(_, blob)| blob)
}

fn local_source(name: &str, package: &Value, files: &Files) -> Option<String> {
    if package.get("link").and_then(Value::as_bool) == Some(true) {
        return Some(format!("{name} is a link to a local folder"));
    }
    let file = package.get("resolved").and_then(Value::as_str)?.strip_prefix("file:")?;
    let file = file.strip_prefix("./").unwrap_or(file);
    let declared = files.get(file).is_some_and(Option::is_some);
    (!declared).then(|| format!("{name} comes from {file}, which is no declared input"))
}

/// Why `npm ci` on these committed files alone could install another tree than in a checkout: workspaces, a local
/// folder, or a local file that is no keyed input.
pub fn unsupported(package: &[u8], lock: &[u8], files: &Files) -> Option<String> {
    let Ok(package) = serde_json::from_slice::<Value>(package) else {
        return Some(format!("{PACKAGE} is not JSON"));
    };
    if package.get("workspaces").is_some() {
        return Some(format!("{PACKAGE} has workspaces"));
    }
    let Ok(lock) = serde_json::from_slice::<Value>(lock) else {
        return Some(format!("{LOCK} is not JSON"));
    };
    let Some(packages) = lock.get("packages").and_then(Value::as_object) else {
        return Some(format!("{LOCK} lists no packages"));
    };
    packages.iter().find_map(|(name, package)| local_source(name, package, files))
}

fn on_path(path_var: &str, name: &str) -> Option<PathBuf> {
    path_var.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

// A file's place, size and time: one replaced in place under the same name counts as another.
fn stamp(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    Some(format!("{} {} {}.{}", path.display(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

// npm's own package behind whatever `npm` on the PATH links to: its version and its package.json's stamp.
fn npm_package(cli: &Path) -> Option<String> {
    cli.ancestors().skip(1).find_map(|dir| {
        let file = dir.join(PACKAGE);
        let package: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
        let version = package.get("version").and_then(Value::as_str)?;
        let npm = package.get("name").and_then(Value::as_str) == Some("npm");
        stamp(&file).filter(|_| npm).map(|stamp| format!("{version} {stamp}"))
    })
}

/// The node and npm a job with `path_var` would run, read without running them; none when npm's package can't be
/// found behind its launcher.
pub fn toolchain(path_var: &str) -> Option<String> {
    let node = on_path(path_var, "node")?.canonicalize().ok()?;
    let npm = on_path(path_var, "npm")?.canonicalize().ok()?;
    Some(format!("node {}\nnpm {} {}", stamp(&node)?, stamp(&npm)?, npm_package(&npm)?))
}

/// A digest of the configured variables the fill gets, npm's `npm_config_*` settings among them and telemetry
/// variables excluded: their values may be credentials, so nothing but this digest leaves the configuration.
pub fn settings(env: &BTreeMap<String, String>) -> String {
    let kept: BTreeMap<&str, &str> =
        env.iter().filter(|(k, _)| !crate::settings::is_telemetry(k)).map(|(k, v)| (k.as_str(), v.as_str())).collect();
    crate::files::sha256_hex(serde_json::json!(kept).to_string().as_bytes())
}

/// The key of a project's snapshot: 32 hex digits over everything the installed tree may depend on, `host` the
/// toolchain and settings.
pub fn key(project: &str, command: &str, files: &Files, host: &[&str]) -> String {
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let all = serde_json::json!([project, command, files, host, platform]);
    crate::files::sha256_hex(all.to_string().as_bytes())[..32].to_owned()
}
