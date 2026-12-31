use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mork_types::config::Cli;

#[derive(Default)]
pub(super) struct Tools {
    pub clis: Vec<Cli>,
    pub links: BTreeMap<String, PathBuf>,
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

impl Tools {
    fn add(&mut self, name: &str, place: &Path, target: &Path) {
        let packaged = npm_package(target).is_some() || name.starts_with("vibe") && python_env(target).is_some();
        if !["/usr/bin", "/bin", "/usr/local/bin"].iter().any(|dir| place.parent() == Some(Path::new(dir))) {
            self.links.insert(name.into(), if packaged { target } else { place }.to_owned());
        }
    }
}

/// The CLIs on `PATH`, which Mork signs in, renews and reads the usage of on the host, and the `node` some run on.
pub(super) fn installed() -> Result<Tools, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut tools = Tools::default();
    for name in ["claude", "codex", "agy", "vibe", "node"] {
        let Some((place, target)) = env::split_paths(&path).find_map(|d| executable(&d, name)) else { continue };
        if name == "vibe" {
            // `vibe` only signs in: renewals and usage reads run the other program.
            let Some((place, target)) = env::split_paths(&path).find_map(|d| executable(&d, "vibe-app-server")) else {
                continue;
            };
            tools.add("vibe-app-server", &place, &target);
        }
        tools.add(name, &place, &target);
        if let Some(cli) = Cli::parse(name) {
            tools.clis.push(cli);
        }
    }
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
