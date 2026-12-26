// What a full card's seat finds read-only under `/run/mork` beside its login: the running build's skills, and a copy of
// what the project's orchestrator put in its card's `work/` folder. Both are renewed before each turn.

use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::jobs::docker_attach::owned::SOCKET_DIR;
use crate::jobs::mini::Folder;
use crate::snapshots::tree;

const MOST_BYTES: u64 = 256 << 20;
const MOST_FILES: usize = 5000;
// How many of the files left out are named to the seat in its prompt. A list beside its inputs names more than that.
const NAMED: usize = 20;
const LEFT_OUT: &str = "inputs.left-out";

/// Brings the container's folder in step with `skills` and with the seat's `inputs`, if it gets any, and returns the
/// inputs that were left out.
pub(super) fn renew(folder: &Folder, skills: Option<&Path>, inputs: Option<&Path>) -> io::Result<Vec<String>> {
    if let Some(from) = skills {
        renew_skills(folder, from)?;
    }
    let mut c = Copying { left: Vec::new(), files: 0, bytes: 0 };
    if let Some(from) = inputs {
        c.folder(from, &folder.inputs(), Path::new(""))?;
    }
    let list = folder.inputs().with_file_name(LEFT_OUT);
    tree::remove(&list)?;
    if c.left.len() > NAMED {
        std::fs::write(&list, c.left.join("\n") + "\n")?;
        std::fs::set_permissions(&list, Permissions::from_mode(0o644))?;
    }
    Ok(c.left)
}

// A build's skills are named by their content, so a copy that is there is the same. The link moves at once.
fn renew_skills(folder: &Folder, from: &Path) -> io::Result<()> {
    let version = from.file_name().unwrap_or_default().to_string_lossy();
    let (link, name) = (folder.skills(), format!("skills.{version}"));
    let to = link.with_file_name(&name);
    let seen = Path::new(SOCKET_DIR).join(&name);
    if !to.exists() {
        let part = link.with_file_name(".skills");
        tree::remove(&part)?;
        Copying { left: Vec::new(), files: 0, bytes: 0 }.folder(from, &part, Path::new(""))?;
        std::fs::rename(&part, &to)?;
    }
    if std::fs::read_link(&link).is_ok_and(|t| t == seen) {
        return Ok(());
    }
    crate::files::link_whole(&link, &seen)?;
    for old in std::fs::read_dir(link.parent().unwrap_or(&link))? {
        let old = old?;
        let earlier = old.file_name().to_string_lossy().starts_with("skills.") && old.file_name() != *name;
        if earlier && old.file_type()?.is_dir() {
            std::fs::remove_dir_all(old.path())?;
        }
    }
    Ok(())
}

struct Copying {
    left: Vec<String>,
    files: usize,
    bytes: u64,
}

impl Copying {
    // Makes `to` hold what `from` does: plain files and folders alone, each readable by the container's user.
    fn folder(&mut self, from: &Path, to: &Path, rel: &Path) -> io::Result<()> {
        std::fs::create_dir_all(to)?;
        std::fs::set_permissions(to, Permissions::from_mode(0o755))?;
        let mut kept = Vec::new();
        let mut entries: Vec<_> = match std::fs::read_dir(from) {
            Ok(all) => all.collect::<Result<_, _>>()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let (src, name) = (e.path(), e.file_name());
            let (dest, rel) = (to.join(&name), rel.join(&name));
            let kind = e.file_type()?;
            if kind.is_dir() {
                if std::fs::symlink_metadata(&dest).is_ok_and(|m| !m.is_dir()) {
                    std::fs::remove_file(&dest)?;
                }
                self.folder(&src, &dest, &rel)?;
            } else if !kind.is_file() || !self.file(&src, &dest)? {
                self.left.push(rel.display().to_string());
                continue;
            }
            kept.push(name);
        }
        for old in std::fs::read_dir(to)? {
            let old = old?;
            if !kept.contains(&old.file_name()) {
                tree::remove(&old.path())?;
            }
        }
        Ok(())
    }

    // False when it is one too many. A copy of the same length and time is the same file.
    fn file(&mut self, from: &Path, to: &Path) -> io::Result<bool> {
        let mut src = mork_sys::open_no_follow(from)?;
        let is = src.metadata()?;
        if !is.is_file() || self.files == MOST_FILES || self.bytes + is.len() > MOST_BYTES {
            return Ok(false);
        }
        (self.files, self.bytes) = (self.files + 1, self.bytes + is.len());
        let same =
            |m: &std::fs::Metadata| m.is_file() && m.len() == is.len() && m.modified().ok() == is.modified().ok();
        if std::fs::symlink_metadata(to).is_ok_and(|m| same(&m)) {
            return Ok(true);
        }
        let part = to.with_file_name(".mork-part");
        tree::remove(&part)?;
        let mut out = std::fs::File::create(&part)?;
        io::copy(&mut src, &mut out)?;
        let runs = is.permissions().mode() & 0o100 != 0;
        out.set_permissions(Permissions::from_mode(if runs { 0o755 } else { 0o644 }))?;
        out.set_modified(is.modified()?)?;
        tree::remove(to)?;
        std::fs::rename(&part, to)?;
        Ok(true)
    }
}

/// Hands a job what `fill` puts into a folder: the seat finds it under `to/<job>`, whole at once, in place of what an
/// earlier job was handed. What is there already stays.
pub(super) fn hand_whole(to: &Path, job: &str, fill: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let dest = to.join(job);
    if dest.exists() {
        return Ok(());
    }
    tree::remove(to)?;
    let part = to.join(format!(".{job}"));
    for dir in [to, part.as_path()] {
        std::fs::create_dir(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o755))?;
    }
    fill(&part)?;
    std::fs::rename(part, dest)
}

/// The same file at `to`, or a copy where the two folders can't share one.
pub(super) fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(drop))
}

/// What the seat is told of the inputs that were left out.
pub(super) fn left_line(left: &[String]) -> String {
    if left.is_empty() {
        return String::new();
    }
    let named: Vec<String> = left.iter().take(NAMED).map(|p| format!("`{p}`")).collect();
    let more = left.len().saturating_sub(NAMED);
    let more =
        if more == 0 { String::new() } else { format!(" and {more} more, all listed in `{SOCKET_DIR}/{LEFT_OUT}`") };
    format!(
        "\n\nThese files of the card's `work/` folder aren't in `/run/mork/inputs/`, being links or special files or past \
         its limit of {MOST_FILES} files and {} MiB: {}{more}.\n",
        MOST_BYTES >> 20,
        named.join(", ")
    )
}

/// The card's own folder in the shared `work/`.
pub(super) fn inputs_of(home: &crate::paths::Home, card: &str) -> PathBuf {
    home.work().join(card)
}
