//! Git in the operator's checkout: a local `/merge` (4.11.3), checked before anything moves, with an optional
//! non-forced backup push after landing. In a project with containers nothing that a landed commit brings runs there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use mork_core::container::runs::plain;
use mork_core::queue::checkout::{Facts, Move};
use mork_types::config::ProjectConfig;

use super::{GitError, git, git_env, mirror};
use crate::jobs::work::NO_HOOKS;
use crate::paths::Home;

const T: Duration = Duration::from_secs(120);

/// The operator's checkout of a project. `quiet`, Git runs there with its hooks and its file-system monitor off.
pub struct Checkout<'a> {
    home: &'a Home,
    dir: &'a Path,
    quiet: bool,
}

impl<'a> Checkout<'a> {
    /// A quiet one is refused while its Git config leaves another way open for a landed file to run.
    pub fn open(home: &'a Home, project: &'a ProjectConfig, quiet: bool) -> Result<Self, GitError> {
        let quiet = quiet || project.container.is_some();
        let dir = Path::new(&project.repo);
        if quiet {
            trusted(home, dir)?;
        }
        Ok(Self { home, dir, quiet })
    }

    fn git_env(&self, args: &[&str], env: &[(String, String)]) -> Result<String, GitError> {
        let mut all = if self.quiet { NO_HOOKS.to_vec() } else { Vec::new() };
        all.extend_from_slice(args);
        git_env(self.home, self.dir, &all, T, env)
    }

    fn git(&self, args: &[&str]) -> Result<String, GitError> {
        self.git_env(args, &[])
    }

    // Where the checkout's base is.
    fn base_at(&self, base: &str) -> Result<String, GitError> {
        let r = format!("refs/heads/{base}^{{commit}}");
        let at = self.git(&["rev-parse", "--verify", "-q", &r]).ok().filter(|s| s.len() == 40);
        at.ok_or_else(|| GitError::Refused(format!("The operator's checkout has no {base}")))
    }
}

/// Git's arguments for a read that moves no file of a project's checkout, and so runs no filter: its config isn't looked
/// at, but its hooks and its file-system monitor are off as for a landing.
pub fn reading<'a>(project: &ProjectConfig, args: &[&'a str]) -> Vec<&'a str> {
    let quiet = project.container.as_ref().map(|_| NO_HOOKS);
    quiet.iter().flatten().chain(args).copied().collect()
}

/// Such a read, in the checkout itself.
pub fn read(home: &Home, project: &ProjectConfig, args: &[&str], timeout: Duration) -> Result<String, GitError> {
    git(home, Path::new(&project.repo), &reading(project, args), timeout)
}

/// Refuses a checkout whose Git config takes something from its own work tree, which a landed commit can change, or
/// names a filter command of its own, which a landed file can call for.
pub fn trusted(home: &Home, dir: &Path) -> Result<(), GitError> {
    let asked = ["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"];
    let places: Vec<PathBuf> = git(home, dir, &asked, T)?.lines().map(PathBuf::from).collect();
    let [top, own, common] = places.as_slice() else {
        return Err(GitError::Refused(format!("{} isn't a Git checkout with files", dir.display())));
    };
    let tree = Tree { top: top.clone(), git: [own.clone(), common.clone()] };
    let config = git(home, dir, &["config", "--list", "--show-scope", "--show-origin", "-z"], T)?;
    let entries: Vec<&str> = config.split('\0').collect();
    match entries.as_chunks::<3>().0.iter().find_map(|[scope, from, entry]| tree.fault(scope, from, entry)) {
        None => Ok(()),
        Some(fault) => Err(GitError::Refused(format!(
            "the Git config of the operator's checkout {} {fault}, so a landed commit could have a command run there. \
             Take that out of the checkout's config first",
            dir.display()
        ))),
    }
}

struct Tree {
    top: PathBuf,
    git: [PathBuf; 2],
}

impl Tree {
    // What one entry of the config opens to a landed commit, in words.
    fn fault(&self, scope: &str, origin: &str, entry: &str) -> Option<String> {
        let from = origin.strip_prefix("file:").map(|file| self.top.join(file));
        if let Some(file) = from.as_ref().filter(|f| self.holds(f)) {
            return Some(format!("is read from {}, a file of its work tree", file.display()));
        }
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        if key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path")) {
            let beside = from.as_deref().and_then(Path::parent).unwrap_or(&self.top);
            let file = match value.strip_prefix("~/") {
                Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
                None => beside.join(value),
            };
            return self.holds(&file).then(|| format!("includes {value}, a file of its work tree"));
        }
        let runs = [".clean", ".smudge", ".process"].iter().any(|end| key.ends_with(end));
        let ours = matches!(scope, "local" | "worktree");
        (ours && runs && key.starts_with("filter.")).then(|| format!("names a filter command of its own, {key}"))
    }

    // Whether a commit could bring the file: in the work tree and outside its Git folder, by its name or by where its
    // links lead now, whether it is there yet or not.
    fn holds(&self, file: &Path) -> bool {
        let within = |file: &Path, of: fn(&Path) -> PathBuf| {
            file.starts_with(of(&self.top)) && !self.git.iter().any(|g| file.starts_with(of(g)))
        };
        within(&plain(file), plain) || within(&real(file), real)
    }
}

// Where the path leads through its links, as far as it exists.
fn real(path: &Path) -> PathBuf {
    let path = plain(path);
    let found = path.ancestors().find_map(|a| Some((a, a.canonicalize().ok()?)));
    match found {
        Some((a, at)) => at.join(path.strip_prefix(a).unwrap_or(Path::new(""))),
        None => path,
    }
}

fn lines(s: &str) -> Vec<String> {
    s.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

// Read right before a move, so `core` decides from what is there then (4.11.3).
fn facts(checkout: &Checkout<'_>, base: &str, cur: &str, target: &str) -> Result<Facts, GitError> {
    let ancestor = |a: &str, b: &str| checkout.git(&["merge-base", "--is-ancestor", a, b]).is_ok();
    Ok(Facts {
        on: checkout.git(&["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default(),
        base: base.to_owned(),
        cur: cur.to_owned(),
        target: target.to_owned(),
        target_in_cur: ancestor(target, cur),
        cur_in_target: ancestor(cur, target),
        touched: lines(&checkout.git(&["diff", "--name-only", cur, target])?),
        changed: lines(&checkout.git(&["diff", "--name-only", "HEAD"])?),
        loose: lines(&checkout.git(&["ls-files", "--others", "--exclude-standard"])?),
        ignored: lines(&checkout.git(&["ls-files", "--others", "--ignored", "--exclude-standard"])?),
    })
}

/// Sets the mirror's base to `target`, where the checkout's base already is, so a take forks from the
/// landed tip (fac-613). A refusal says the checkout moved and retrying finishes the mirror.
pub fn follow(home: &Home, mirror_dir: &Path, base: &str, target: &str) -> Result<(), GitError> {
    mirror::set_ref(home, mirror_dir, &format!("refs/heads/{base}"), target).map_err(|e| {
        GitError::Refused(format!(
            "{base} in the operator's checkout already moved to {target}, but the mirror's {base} couldn't follow: {e}. \
             Retry finishes it"
        ))
    })
}

/// Moves the checkout's base, then the mirror's, to `target`; or reports `base_moved` with the tip when
/// a join is needed first. A mirror that can't follow fails with the checkout moved: a retry sets it alone.
pub fn move_base(
    checkout: &Checkout<'_>,
    mirror_dir: &Path,
    card: &str,
    base: &str,
    target: &str,
) -> Result<Value, GitError> {
    let home = checkout.home;
    let cur = checkout.base_at(base)?;
    if cur != target {
        let r = format!("refs/mork/land-{card}");
        mirror::set_ref(home, mirror_dir, &r, target)?;
        let from = mirror_dir.display().to_string();
        checkout.git(&["fetch", "-q", "--no-tags", &from, &r])?;
    }
    match mork_core::queue::checkout::decide(&facts(checkout, base, &cur, target)?) {
        Move::Done => {
            follow(home, mirror_dir, base, target)?;
            Ok(json!({"base_moved": false, "before": cur, "after": target}))
        }
        Move::Refused(why) => Err(GitError::Refused(why)),
        Move::BaseMoved => {
            mirror::fetch(home, mirror_dir, &checkout.dir.display().to_string(), &[])?;
            Ok(json!({"base_moved": true, "base_tip": cur}))
        }
        Move::FastForward => {
            checkout.git(&["merge", "-q", "--ff-only", target])?;
            let after = checkout.base_at(base).unwrap_or_default();
            let head = checkout.git(&["rev-parse", "HEAD"]).unwrap_or_default();
            if after != target || head != target {
                return Err(GitError::Refused(format!(
                    "after the merge {base} is at {after} and HEAD at {head}, not at {target}"
                )));
            }
            follow(home, mirror_dir, base, target)?;
            Ok(json!({"base_moved": false, "before": cur, "after": target}))
        }
    }
}

/// Pushes the current base to its configured backup remote, without forcing or asking for input.
pub fn push_backup(checkout: &Checkout<'_>, base: &str, remote: &str) -> Result<Value, GitError> {
    let branch = format!("refs/heads/{base}:refs/heads/{base}");
    let env = [("GIT_SSH_COMMAND".into(), "ssh -o BatchMode=yes".into())];
    checkout.git_env(&["push", "--", remote, &branch], &env)?;
    Ok(json!({}))
}

/// After a crash (2.5.2): the base at the target is done; at `from`, the move runs; anywhere
/// else, it is held.
pub fn found(checkout: &Checkout<'_>, base: &str, from: &str, target: &str) -> Result<Option<Value>, GitError> {
    let cur = checkout.base_at(base)?;
    if cur == target {
        Ok(Some(json!({"base_moved": false, "before": from, "after": target})))
    } else if cur == from {
        Ok(None)
    } else {
        Err(GitError::Refused(format!("{base} is at {cur}: neither where the merge started nor its target")))
    }
}
