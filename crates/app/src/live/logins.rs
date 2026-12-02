// A scratch renewal spends the real refresh token, so a changed credential must be returned.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;

use mork_engine::{files::sha256_hex, login_files, paths::Home};

#[derive(Debug)]
struct Copy {
    real: PathBuf,
    scratch: PathBuf,
    rel: PathBuf,
    hash: String,
}

#[derive(Debug, Default)]
pub struct Logins {
    copied: Vec<Copy>,
}

impl Logins {
    /// Copies the real logins the scratch CLIs use: Codex's, and the Claude pool the scratch config names.
    pub fn copy_in(real: &Home, scratch: &Home, claude: Option<&str>) -> Result<Self, String> {
        let mut copied = Vec::new();
        let claude = claude.map(login_files::claude_dir);
        let pool = claude.iter().flat_map(|dir| {
            [login_files::CLAUDE_CREDENTIALS, login_files::CLAUDE_CONFIG].map(|file| (false, dir.join(file)))
        });
        let codex = [(false, PathBuf::from(login_files::CODEX)), (true, PathBuf::from(".codex/config.toml"))];
        for (in_login_home, rel) in pool.chain(codex) {
            let root = |h: &Home| if in_login_home { h.login_home() } else { h.logins() };
            let (real, scratch) = (root(real), root(scratch));
            let bytes = match login_files::read(&real, &rel) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{}: {e}", rel.display())),
            };
            if let Some(parent) = scratch.join(&rel).parent() {
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent).map_err(|e| e.to_string())?;
            }
            login_files::Destination::new(&scratch, &rel).and_then(|d| d.replace(&bytes)).map_err(|e| e.to_string())?;
            copied.push(Copy { real, scratch, rel, hash: sha256_hex(&bytes) });
        }
        Ok(Self { copied })
    }

    pub fn give_back(&self) -> Vec<String> {
        let mut said = Vec::new();
        for copy in &self.copied {
            let (f, path) = (copy.rel.display(), copy.rel.as_path());
            let Ok(bytes) = login_files::read(&copy.scratch, path) else { continue };
            if sha256_hex(&bytes) == copy.hash {
                continue;
            }
            if !login_files::read(&copy.real, path).is_ok_and(|b| sha256_hex(&b) == copy.hash) {
                said.push(format!("{f}: the real login changed during live-check and was kept"));
                continue;
            }
            let result = login_files::Destination::new(&copy.real, path).and_then(|d| d.replace(&bytes));
            said.push(match result {
                Ok(()) => format!("{f}: renewed by a scratch CLI, written back"),
                Err(e) => format!("{f}: could not write the renewed login back: {e}"),
            });
        }
        said
    }
}
