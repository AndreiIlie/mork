//! The engine prepares a private home for each seat and mounts only the shared leaves.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use mork_types::config::{Cli, MorkConfig};
use serde_json::Value;

use crate::jobs::wall::WallPlaces;
use crate::{agy_login, login_files, paths::Home, vibe_login};

/// The plugin of a home that gives agy the operator's output style.
pub const STYLE_PLUGIN: &str = ".gemini/config/plugins/operator-style";

pub(crate) fn mkdir(root: &Path, rel: &Path) -> io::Result<()> {
    let mut path = PathBuf::new();
    for part in rel.components() {
        path.push(part);
        mork_sys::mkdir_beneath(root, &path)?;
    }
    Ok(())
}

pub(crate) fn git_user(author: &str) -> (&str, &str) {
    let author = author.trim();
    author.split_once('<').map_or((author, ""), |(n, e)| (n.trim(), e.trim_end_matches('>').trim()))
}

pub(crate) fn git_identity(author: &str) -> String {
    let (name, email) = git_user(author);
    let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    format!("[user]\n\tname = \"{}\"\n\temail = \"{}\"\n", escape(name), escape(email))
}

/// Applies the home after configured environment overrides, for each job that shares logins: a Claude job's
/// credentials are its pool's alone, and a Claude job with no pool has none.
pub fn env(home: &Home, dir: &Path, account: Option<&str>, vars: &mut BTreeMap<String, String>) {
    vars.remove("CODEX_HOME");
    vars.remove("CLAUDE_CONFIG_DIR");
    vars.remove("CLAUDE_SECURESTORAGE_CONFIG_DIR");
    vars.retain(|k, _| !k.eq_ignore_ascii_case("VIBE_HOME"));
    vars.insert("HOME".into(), dir.display().to_string());
    if let Some(name) = account {
        vars.insert("CLAUDE_SECURESTORAGE_CONFIG_DIR".into(), home.claude_login(name).display().to_string());
    }
}

/// Strips API-key and `VIBE_*` overrides case-insensitively and pins Vibe to isolated OIDC file storage.
pub fn vibe_env(vars: &mut BTreeMap<String, String>) {
    vars.retain(|k, _| {
        !k.eq_ignore_ascii_case("MISTRAL_API_KEY")
            && !k.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("VIBE_"))
    });
    vars.insert("VIBE_TOKEN_STORE".into(), "file".into());
    vars.insert("VIBE_CLI_OIDC_ENABLED".into(), "1".into());
    vars.insert("VIBE_DISABLE_EXTERNAL_MONITORING".into(), "1".into());
}

// Codex's login files in a home, and the shared ones they are links to.
const CODEX_LINKS: [(&str, &str); 2] =
    [(".codex/auth.json", login_files::CODEX), (".codex/auth.lock", login_files::CODEX_WRITERS[0])];

fn folders(home: &Home, dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let logins = home.logins();
    std::fs::create_dir_all(&logins)?;
    for name in ["claude", "codex", "agy", "vibe"] {
        mork_sys::mkdir_beneath(&logins, Path::new(name))?;
    }
    Ok(())
}

/// Readies the login home for a sign-in.
pub fn login_home(home: &Home) -> io::Result<()> {
    folders(home, &home.login_home())
}

/// Links the login home's Codex login to the shared one. In no wall, Codex would follow a link that a seat put in its
/// place, so that is refused.
pub fn link_codex_login(home: &Home) -> io::Result<()> {
    let (dir, logins) = (home.login_home(), home.logins());
    mkdir(&dir, Path::new(".codex"))?;
    for (local, shared) in CODEX_LINKS {
        login_files::replaceable(&logins, Path::new(shared))?;
        // A sign-in cut before it published left its login here.
        if shared == login_files::CODEX && login_files::regular(&dir, Path::new(local)).is_ok() {
            continue;
        }
        mork_sys::link_beneath(&dir, Path::new(local), &logins.join(shared))?;
    }
    Ok(())
}

// Prepares the private CLI home and binds only a Codex or Claude job's own login folder read-write, a Claude job's
// its pool's. An agy seat gets a private copy of the shared login, and no wall holds agy's login folder.
fn login_places(home: &Home, dir: &Path, cli: Cli, account: Option<&str>, places: &mut WallPlaces) -> io::Result<()> {
    folders(home, dir)?;
    let logins = home.logins();
    if cli == Cli::Codex {
        mkdir(dir, Path::new(".codex"))?;
        for (local, shared) in CODEX_LINKS {
            mork_sys::link_beneath(dir, Path::new(local), &logins.join(shared))?;
        }
    }
    // A Vibe seat's copy is seeded by `vibe_login::seed_for_identity`.
    if cli == Cli::Agy {
        agy_login::seed(home, dir)?;
    }
    places.agent_home = dir.display().to_string();
    let own = match (cli, account) {
        (Cli::Claude, Some(name)) => Some(login_files::claude_dir(name)),
        (Cli::Claude | Cli::Agy | Cli::Vibe, _) => None,
        (Cli::Codex, _) => Some(PathBuf::from(cli.as_str())),
    };
    if let Some(rel) = own {
        mkdir(&logins, &rel)?;
        places.read_write.push(logins.join(rel).display().to_string());
    }
    mask_state_folder(cli, dir, Cli::Agy, Path::new(agy_login::STATE), places)?;
    mask_state_folder(cli, dir, Cli::Vibe, Path::new(vibe_login::STATE), places)?;
    Ok(())
}

fn mask_state_folder(cli: Cli, dir: &Path, owner: Cli, state: &Path, places: &mut WallPlaces) -> io::Result<()> {
    if cli == owner {
        return Ok(());
    }
    if mork_sys::open_beneath(dir, state).and_then(|f| f.metadata()).is_ok_and(|m| m.is_dir()) {
        let path = std::fs::canonicalize(dir)?.join(state);
        places.masked.push(crate::files::HiddenPath { path, directory: true });
    }
    Ok(())
}

pub(crate) fn prepare(
    home: &Home,
    dir: &Path,
    (cli, account): (Cli, Option<&str>),
    author: &str,
    style: Option<&str>,
    places: &mut WallPlaces,
) -> io::Result<()> {
    login_places(home, dir, cli, account, places)?;
    mork_sys::write_beneath(dir, Path::new(".gitconfig"), git_identity(author).as_bytes())?;
    if cli == Cli::Agy {
        style_plugin(dir, style)?;
    }
    if cli == Cli::Claude {
        let rel = Path::new(login_files::CLAUDE_CONFIG);
        let source = match account {
            Some(name) => account_json(&home.logins(), &login_files::claude_dir(name).join(rel))?,
            None => serde_json::json!({}),
        };
        let mut local = account_json(dir, rel)?;
        crate::claude_accounts::account_fields(&mut local, &source).map_err(io::Error::other)?;
        mork_sys::write_beneath(dir, rel, &serde_json::to_vec(&local)?)?;
    }
    Ok(())
}

// agy enables a plugin folder by its manifest alone, so removing both files leaves no plugin.
fn style_plugin(dir: &Path, style: Option<&str>) -> io::Result<()> {
    let plugin = Path::new(STYLE_PLUGIN);
    let Some(text) = style else {
        return style_files("")
            .iter()
            .rev()
            .try_for_each(|(name, _)| mork_sys::remove_beneath(dir, &plugin.join(name)));
    };
    mkdir(dir, &plugin.join("rules"))?;
    style_files(text).iter().try_for_each(|(name, bytes)| mork_sys::write_beneath(dir, &plugin.join(name), bytes))
}

/// The files of that plugin, by their paths in it.
pub fn style_files(text: &str) -> [(&'static str, &[u8]); 2] {
    [("plugin.json", br#"{"name":"operator-style"}"#), ("rules/AGENTS.md", text.as_bytes())]
}

fn account_json(dir: &Path, rel: &Path) -> io::Result<Value> {
    match login_files::regular(dir, rel) {
        Ok(file) => Ok(serde_json::from_reader(file)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(serde_json::json!({})),
        Err(e) => Err(e),
    }
}

pub(crate) fn caches(root: &Path, dir: &Path, config: &MorkConfig, places: &mut WallPlaces) -> io::Result<()> {
    for (entries, folder) in [(&config.caches, true), (&config.cache_files, false)] {
        for name in entries {
            let rel = Path::new(name);
            for base in [root, dir] {
                if folder {
                    mkdir(base, rel)?;
                } else {
                    mkdir(base, rel.parent().unwrap_or(Path::new("")))?;
                    let file = mork_sys::append_beneath(base, rel)?;
                    if !file.metadata()?.is_file() {
                        return Err(io::Error::other(format!("expected a regular cache file at {name}")));
                    }
                }
            }
            places.caches.push((root.join(rel).display().to_string(), dir.join(rel).display().to_string()));
        }
    }
    Ok(())
}
