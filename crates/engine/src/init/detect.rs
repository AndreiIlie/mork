use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mork_types::config::Cli;

const PROXIES: &[&str] = &["rustc", "rustdoc", "rustfmt", "cargo-fmt", "cargo-clippy", "clippy-driver", "rustup"];

#[derive(Default)]
pub(super) struct Tools {
    pub clis: Vec<Cli>,
    pub mounts: BTreeSet<PathBuf>,
    pub links: BTreeMap<String, PathBuf>,
    pub rustup: Option<PathBuf>,
    pub cargo: bool,
    pub npm: bool,
}

fn ephemeral(path: &Path) -> bool {
    ["/run", "/tmp", "/var/tmp"].iter().any(|root| path.starts_with(root))
}

fn executable(dir: &Path, name: &str) -> Option<(PathBuf, PathBuf)> {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let place = dir.canonicalize().ok()?.join(name);
    let metadata = fs::metadata(&place).ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 || ephemeral(&place) {
        return None;
    }
    let target = place.canonicalize().ok()?;
    Some((place, target))
}

fn npm_package(target: &Path) -> Option<&Path> {
    let modules = target.ancestors().find(|p| p.ends_with("lib/node_modules"))?;
    let first = target.ancestors().find(|p| p.parent() == Some(modules))?;
    if first.file_name()?.as_encoded_bytes().starts_with(b"@") {
        target.ancestors().find(|p| p.parent() == Some(first))
    } else {
        Some(first)
    }
}

// The Python environment a program is installed in, as uv, pipx and venv make them.
fn python_env(target: &Path) -> Option<&Path> {
    target.ancestors().skip(1).find(|p| p.join("pyvenv.cfg").is_file())
}

// The folder of the Python an environment runs on, when it is an installation of its own inside `home`.
fn base_python(env: &Path, home: &Path) -> Option<PathBuf> {
    let settings = fs::read_to_string(env.join("pyvenv.cfg")).ok()?;
    let bin = settings.lines().filter_map(|l| l.split_once('=')).find(|(key, _)| key.trim() == "home")?.1.trim();
    let root = Path::new(bin).parent()?;
    let own = fs::read_dir(root.join("lib")).ok()?.flatten().any(|e| e.path().join("os.py").is_file());
    (root.starts_with(home) && own).then(|| root.to_owned())
}

impl Tools {
    fn add(&mut self, name: &str, place: &Path, target: &Path, home: &Path) {
        let env = python_env(target).filter(|_| name.starts_with("vibe"));
        self.mounts.extend(env.and_then(|env| base_python(env, home)));
        let package = npm_package(target).or(env);
        let mount = package.unwrap_or_else(|| if place.starts_with(home) { place } else { target });
        if mount.starts_with(home) {
            self.mounts.insert(mount.to_owned());
        }
        if !["/usr/bin", "/bin", "/usr/local/bin"].iter().any(|dir| place.parent() == Some(Path::new(dir))) {
            self.links.insert(name.into(), if package.is_some() { target } else { place }.to_owned());
        }
    }

    fn add_rustup(&mut self, root: PathBuf, home: &Path, entries: impl Iterator<Item = PathBuf>) {
        if root.starts_with(home) {
            self.mounts.extend(entries);
        }
        self.rustup = Some(root);
    }
}

pub(super) fn installed(home: &Path, data: &Path) -> Result<Tools, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut tools = Tools::default();
    for name in ["claude", "codex", "agy", "vibe", "node", "npm", "npx", "cargo"] {
        let Some((place, target)) = env::split_paths(&path).find_map(|d| executable(&d, name)) else { continue };
        if name == "vibe" {
            // `vibe` only signs in: turns, renewals and usage reads run the other program.
            let Some((place, target)) = env::split_paths(&path).find_map(|d| executable(&d, "vibe-app-server")) else {
                continue;
            };
            tools.add("vibe-app-server", &place, &target, home);
        }
        tools.add(name, &place, &target, home);
        if let Some(cli) = Cli::parse(name) {
            tools.clis.push(cli);
        }
        tools.npm |= name == "npm";
        if name == "cargo" {
            tools.cargo = true;
            let dir = place.parent().ok_or("cargo has no parent folder")?;
            for proxy in PROXIES {
                if let Some((p, t)) = executable(dir, proxy) {
                    tools.add(proxy, &p, &t, home);
                }
            }
            let root = env::var_os("RUSTUP_HOME").map_or_else(|| home.join(".rustup"), PathBuf::from);
            if root.is_dir() {
                let root = root.canonicalize().map_err(|e| e.to_string())?;
                let entries = ["toolchains", "update-hashes", "settings.toml"].map(|n| root.join(n));
                tools.add_rustup(root, home, entries.into_iter().filter(|p| p.exists()));
            }
        }
    }
    // A folder that also holds Mork's own, or most of the home as `~/.local` does, would show it all to every seat.
    let private = [data, &home.join(".local/share")];
    tools.mounts.retain(|mount| !private.iter().any(|own| own.starts_with(mount)));
    if tools.clis.is_empty() {
        return Err("install claude, codex, agy or vibe and put it on PATH (Vibe: uv tool install mistral-vibe, for \
             vibe and vibe-app-server)"
            .into());
    }
    Ok(tools)
}

// A source checkout's built pages, two folders above a binary in its `target/<profile>/`.
pub(super) fn web_assets(bin: &Path) -> Option<PathBuf> {
    let dist = bin.parent()?.ancestors().nth(2)?.join("web/dist");
    dist.join("index.html").is_file().then_some(dist)
}
