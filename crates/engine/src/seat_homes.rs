//! The login home that the account commands on the host work in, and what a CLI's home is given anywhere.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::{login_files, paths::Home};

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

/// Links the login home's Codex login to the shared one. Codex would follow a link that a seat put in its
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

/// The files of that plugin, by their paths in it.
pub fn style_files(text: &str) -> [(&'static str, &[u8]); 2] {
    [("plugin.json", br#"{"name":"operator-style"}"#), ("rules/AGENTS.md", text.as_bytes())]
}
