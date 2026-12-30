// A full card's seat finds its skills under `/run/mork/skills`. Claude is told that folder; Codex, agy and Vibe look for each
// skill in their user's own `~/.agents/skills`, where a link to it is enough.

use std::io::{self, ErrorKind};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// Links the skills the turn was handed, if any. A skill of the image's own keeps its name.
pub(super) fn linked() -> Result<(), String> {
    let from = super::handed_skills();
    if !from.exists() {
        return Ok(());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("the image's user has no HOME")?;
    let to = home.join(".agents/skills");
    link_all(&from, &to)
        .map_err(|e| format!("the turn's skills can't be linked in `{}`, so the task wasn't sent: {e}", to.display()))
}

fn link_all(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for old in std::fs::read_dir(to)? {
        let old = old?.path();
        // A link of an earlier turn's may name a skill that is gone.
        if std::fs::read_link(&old).is_ok_and(|t| t.starts_with(from)) {
            std::fs::remove_file(&old)?;
        }
    }
    for skill in std::fs::read_dir(from)? {
        let skill = skill?;
        if !skill.path().join("SKILL.md").exists() {
            continue;
        }
        match symlink(skill.path(), to.join(skill.file_name())) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    Ok(())
}
