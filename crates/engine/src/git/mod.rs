//! The engine's git (1.12.2): on the operator's checkouts and the engine's own repositories, never
//! on an agent's clone (1.2.4), each command a short one through `jobs`.

pub mod checkout;
pub mod import;
pub mod mirror;

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use crate::jobs::launch;
use crate::paths::Home;

const SHORT: Duration = Duration::from_secs(20);

/// What went wrong with a git command, or with what the engine checked around it.
#[derive(Debug)]
pub enum GitError {
    /// git couldn't run, or didn't finish in time.
    Run { args: String, source: std::io::Error },
    /// git ran and refused: its own words.
    Failed { args: String, stderr: String },
    /// A file around the command (a mirror's folder).
    Io { path: std::path::PathBuf, source: std::io::Error },
    /// The engine's own check refused, before or after git: why.
    Refused(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Run { args, source } => write!(f, "git {args}: {source}"),
            Self::Failed { args, stderr } if stderr.is_empty() => {
                write!(f, "git {} failed", args.split(' ').next().unwrap_or_default())
            }
            Self::Failed { stderr, .. } => write!(f, "{stderr}"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Refused(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for GitError {}

impl From<GitError> for String {
    fn from(e: GitError) -> Self {
        e.to_string()
    }
}

/// Runs git in a folder (a mirror or the operator's checkout); its trimmed output, or git's words.
pub fn git(home: &Home, dir: &Path, args: &[&str], timeout: Duration) -> Result<String, GitError> {
    git_env(home, dir, args, timeout, &[])
}

/// As [`git`], with variables (a token's header) that never reach the argv.
pub fn git_env(
    home: &Home,
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    env: &[(String, String)],
) -> Result<String, GitError> {
    let stdout = run(Some(home), dir, args, timeout, env)?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
}

/// Reads a UTF-8 value before init can write logs, preserving any whitespace in a checkout path.
pub(crate) fn unlogged(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    let mut stdout = run(None, dir, args, SHORT, &[])?;
    if stdout.last() == Some(&b'\n') {
        stdout.pop();
    }
    String::from_utf8(stdout)
        .map_err(|_| GitError::Refused(format!("{}: git returned a non-UTF-8 value", dir.display())))
}

fn run(
    home: Option<&Home>,
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    env: &[(String, String)],
) -> Result<Vec<u8>, GitError> {
    let out = run_output(home, dir, args, timeout, env)?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(GitError::Failed { args: args.join(" "), stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned() })
    }
}

fn run_output(
    home: Option<&Home>,
    dir: &Path,
    args: &[&str],
    timeout: Duration,
    env: &[(String, String)],
) -> Result<Output, GitError> {
    let mut argv = vec!["git"];
    argv.extend_from_slice(args);
    let mut all: Vec<(String, String)> = vec![("GIT_TERMINAL_PROMPT".into(), "0".into())];
    all.extend_from_slice(env);
    match home {
        Some(home) => launch::short_env(home.root(), &argv, dir, timeout, &all),
        None => launch::short_unlogged(&argv, dir, timeout, &all),
    }
    .map_err(|source| GitError::Run { args: args.join(" "), source })
}

/// The environment that gives git a token's header for one command (`GIT_CONFIG_*`), so the
/// token is never in an argv or a file.
pub fn token_env(header: &str) -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "http.extraHeader".into()),
        ("GIT_CONFIG_VALUE_0".into(), format!("Authorization: {header}")),
    ]
}

/// Whether `commit` is on `base`, read without fetching (1.8.5); `None` when git can't say. `base`
/// is the branch, never a tag of the same name (M5.10).
pub fn on_master(home: &Home, repo: &Path, base: &str, commit: &str) -> Option<bool> {
    let branch = if base.starts_with("refs/") { base.to_owned() } else { format!("refs/heads/{base}") };
    let out = launch::short(home.root(), &["git", "merge-base", "--is-ancestor", commit, &branch], repo, SHORT).ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Whether `older` is `newer` or one of its ancestors, read without fetching. `None` when git
/// can't say.
pub fn descends(home: &Home, repo: &Path, older: &str, newer: &str) -> Option<bool> {
    let out = launch::short(home.root(), &["git", "merge-base", "--is-ancestor", older, newer], repo, SHORT).ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Resolves a commit to its full hash.
pub fn resolve(home: &Home, repo: &Path, commit: &str) -> Result<String, GitError> {
    let spec = format!("{commit}^{{commit}}");
    let out = launch::short(home.root(), &["git", "rev-parse", "--verify", "--quiet", &spec], repo, SHORT)
        .map_err(|source| GitError::Run { args: format!("rev-parse {spec}"), source })?;
    let full = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() && full.len() == 40 {
        Ok(full)
    } else {
        Err(GitError::Refused(format!("{commit} isn't a commit of Mork repo")))
    }
}

/// Writes the commit's files to `tar`, with `options` of git's own before the command.
pub fn archive(home: &Home, repo: &Path, options: &[&str], commit: &str, tar: &Path) -> Result<(), GitError> {
    let tar_s = tar.display().to_string();
    let args = [&["git"], options, &["archive", "--format=tar", "-o", &tar_s, commit]].concat();
    let out = launch::short(home.root(), &args, repo, Duration::from_secs(120))
        .map_err(|source| GitError::Run { args: format!("archive {commit}"), source })?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = format!("git archive: {}", String::from_utf8_lossy(&out.stderr).trim());
        Err(GitError::Failed { args: format!("archive {commit}"), stderr })
    }
}

/// A checkout's HEAD commit, read from its `.git` files with no git process (a folder read
/// every two seconds), supporting checkout roots, subfolders and linked worktrees: `None` when it can't be read so.
pub fn head_of(dir: &Path) -> Option<String> {
    refs::head_of(dir)
}

/// Reads `git merge-tree --write-tree -z` output: the merged tree and, when `conflicted`, the sorted,
/// deduplicated conflicted paths (`--name-only`); `None` when no tree id leads the output.
pub(crate) fn parse_merge_tree(text: &str, conflicted: bool) -> Option<(String, Vec<String>)> {
    let mut parts = text.split('\0');
    let tree = parts.next()?.trim();
    if tree.len() < 40 || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut conflicts = Vec::new();
    if conflicted {
        conflicts.extend(parts.take_while(|p| !p.is_empty()).map(str::to_owned));
        conflicts.sort();
        conflicts.dedup();
    }
    Some((tree.to_owned(), conflicts))
}

mod refs;
