//! A seat's clone in its container: made in the project's folder of the image, whose ignored files stay, and made again in
//! place for each round of a review, whatever its seat left of it.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};

use mork_core::reviews::registry::{EXISTING, FOLDER};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::container_work::{UNUSED, refused};
use super::work::{
    BundleIn, RebasePrevious, WorkError, dirty_paths, fetch_in, git, git_no_hooks, io_err, local_base, project_previous,
};
use crate::snapshots::tree;

// In a clone's `.git`: Mork made it. One is made only while its seat never used it, or is told to be made again.
const MADE: &str = "mork/clone";
// All that a review seat's `.git` keeps through its rounds.
const KEPT: &str = "mork";
// Everything that Git neither tracks nor ignores, repositories in it too.
const CLEAN: [&str; 3] = ["clean", "-q", "-ffd"];

/// A clone made in the project's folder of the image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fresh {
    pub start: BundleIn,
    /// The branch it stands on, or none for a detached head.
    pub branch: Option<String>,
    pub base: Option<BundleIn>,
    pub local_base: Option<String>,
    /// The name and email address its commits are made under.
    pub author: (String, String),
    /// What a review round's holds besides.
    pub round: Option<Beside>,
}

/// What the clone of a review round holds beside its commit.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Beside {
    /// The seat has a clone already, of an earlier round.
    pub again: bool,
    /// The commits that the round's own doesn't hold.
    pub ins: Vec<BundleIn>,
    /// The refs at commits that it does hold.
    pub refs: Vec<(String, String)>,
    pub rebase_previous: Option<RebasePrevious>,
    /// The refs of `ins` that go once their commits are in.
    pub passing: Vec<String>,
}

fn runs(program: &str) -> bool {
    let quiet = Command::new(program).arg("--version").stdin(Stdio::null()).output();
    !matches!(quiet, Err(e) if e.kind() == io::ErrorKind::NotFound)
}

// The folder is the image's, with its dependencies: only a user who owns it can have a clone there.
fn usable(dir: &Path) -> Result<(), WorkError> {
    for program in ["git", "tar"] {
        if !runs(program) {
            return refused(format!("the image has no `{program}`, which a clone in the container needs"));
        }
    }
    let shown = dir.display();
    if !dir.exists() && std::fs::create_dir_all(dir).is_err() {
        return refused(format!("the image has no folder {shown}, and its user can't make it"));
    }
    let owner = |p: &Path| std::fs::metadata(p).map(|m| m.uid()).map_err(io_err(p.display().to_string()));
    if owner(dir)? != owner(Path::new("/proc/self"))? {
        return refused(format!("{shown} doesn't belong to the image's user, who can't write a clone there"));
    }
    Ok(())
}

// A clone cut short, or one whose end was never heard of, goes with the files it checked out.
fn cleared(dir: &Path) -> Result<(), WorkError> {
    let git_dir = dir.join(".git");
    if std::fs::symlink_metadata(&git_dir).is_err() {
        return Ok(());
    }
    // One cut short before its mark is a folder of Mork's alone, not a repository.
    let begun = git_dir.join(KEPT).is_dir() && !git_dir.join("HEAD").exists();
    if !begun && !git_dir.join(MADE).exists() {
        return refused(format!("the image brings a repository of its own at {}: build it without one", dir.display()));
    }
    for path in git(dir, &["ls-files", "-z"]).unwrap_or_default().split('\0').filter(|p| !p.is_empty()) {
        let _ = std::fs::remove_file(dir.join(path));
    }
    std::fs::remove_dir_all(&git_dir).map_err(io_err(git_dir.display().to_string()))
}

// All of the seat's repository goes but `.git/mork/`: its commits, refs, settings, hooks and locks.
fn emptied(git_dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(git_dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return std::fs::remove_file(git_dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    for entry in std::fs::read_dir(git_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            std::fs::remove_file(entry.path())?;
        } else if entry.file_name() != KEPT {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

// An empty repository in place of the seat's, and the files gone that were tracked in that one or that it didn't ignore.
fn started_over(dir: &Path, scratch: &Path) -> Result<(), WorkError> {
    let git_dir = dir.join(".git");
    let (index, old) = (git_dir.join("index"), scratch.join("old-index"));
    let indexed = std::fs::copy(&index, &old).is_ok();
    emptied(&git_dir).map_err(io_err(git_dir.display().to_string()))?;
    // The seat's next turn is handed the numbered findings as they are then: only what it wrote under `new/` stays.
    let numbered = dir.join(FOLDER).join(EXISTING);
    tree::remove(&numbered).map_err(io_err(numbered.display().to_string()))?;
    init(dir)?;
    // An index that the seat broke names nothing: the cleaning after the checkout finds what is left then.
    if indexed && std::fs::copy(&old, &index).is_ok() {
        let _ = git_no_hooks(dir, &CLEAN);
        let _ = git_no_hooks(dir, &["rm", "-r", "-q", "-f", "--ignore-unmatch", "--", "."]);
        std::fs::remove_file(&index).map_err(io_err(index.display().to_string()))?;
    }
    Ok(())
}

// Marked before Git begins, so that one cut short at any point is known for Mork's. The image's own templates could bring
// hooks.
fn init(dir: &Path) -> Result<(), WorkError> {
    marked(dir).map_err(io_err("the new clone"))?;
    git(dir, &["init", "-q", "--template="]).map(|_| ())
}

fn marked(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir.join(".git").join(KEPT))?;
    std::fs::write(dir.join(".git").join(MADE), b"")?;
    std::fs::write(dir.join(UNUSED), b"")?;
    std::fs::create_dir_all(dir.join(".git/mork/handoff"))
}

/// Makes the clone, or makes it again for its seat's next round, and says what became of the round before in it.
pub(super) fn clone(
    dir: &Path,
    f: &Fresh,
    handed: &impl Fn(&BundleIn) -> BundleIn,
    scratch: &Path,
) -> Result<Value, WorkError> {
    usable(dir)?;
    let again = f.round.as_ref().is_some_and(|r| r.again);
    if again {
        started_over(dir, scratch)?;
    } else {
        cleared(dir)?;
        init(dir)?;
    }
    git(dir, &["config", "user.name", &f.author.0])?;
    git(dir, &["config", "user.email", &f.author.1])?;
    for b in f.base.iter().chain([&f.start]) {
        fetch_in(dir, &handed(b))?;
    }
    // The index first: a clone cut short then knows every file it may have written.
    git_no_hooks(dir, &["read-tree", &f.start.into])?;
    let place: Vec<&str> = f.branch.as_deref().map_or(vec!["--detach"], |b| vec!["--no-track", "-B", b]);
    let argv: Vec<&str> = ["checkout", "-q", "-f"].into_iter().chain(place).chain([f.start.into.as_str()]).collect();
    git_no_hooks(dir, &argv)?;
    local_base(dir, f.local_base.as_deref(), f.branch.as_deref().unwrap_or_default())?;
    if again {
        git_no_hooks(dir, &CLEAN)?;
    }
    alone(dir, again)?;
    f.round.as_ref().map_or(Ok(json!({})), |r| beside(dir, r, handed))
}

// The commit's files are all there is but for ignored ones.
fn alone(dir: &Path, again: bool) -> Result<(), WorkError> {
    let left = dirty_paths(&git_no_hooks(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?);
    if left.is_empty() {
        return Ok(());
    }
    let named = left.iter().take(10).map(String::as_str).collect::<Vec<_>>().join(", ");
    let (dir, count) = (dir.display(), left.len());
    refused(if again {
        format!(
            "{count} files in {dir} changed while the clone was made for the round: {named}. A script that still runs \
             in the container may write there"
        )
    } else {
        format!(
            "the image has files in {dir} that the commit neither tracks nor ignores ({count} in all): {named}. Build \
             the image without them, or have the project ignore them, then start the card again"
        )
    })
}

fn beside(dir: &Path, r: &Beside, handed: &impl Fn(&BundleIn) -> BundleIn) -> Result<Value, WorkError> {
    for b in &r.ins {
        fetch_in(dir, &handed(b))?;
    }
    for (name, at) in &r.refs {
        git_no_hooks(dir, &["update-ref", name, at])?;
    }
    let rebased = r.rebase_previous.as_ref().and_then(|p| project_previous(dir, p));
    for name in &r.passing {
        git_no_hooks(dir, &["update-ref", "-d", name])?;
    }
    Ok(rebased.map_or(json!({}), |v| json!({"rebased": v})))
}
