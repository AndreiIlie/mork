//! The mirrors (4.2.1): bare repositories the engine owns, never inside a wall.

use std::path::Path;
use std::time::Duration;

use mork_types::arena::answer::FileDiff;
use mork_types::review::Contents;

use super::{GitError, git, git_env};
use crate::paths::Home;

const FETCH: Duration = Duration::from_secs(300);

/// A mirror's folder, made bare the first time.
pub fn ensure(home: &Home, project: &str) -> Result<std::path::PathBuf, GitError> {
    let m = home.mirrors().join(project);
    if !m.join("HEAD").exists() {
        std::fs::create_dir_all(&m).map_err(|source| GitError::Io { path: m.clone(), source })?;
        git(home, &m, &["init", "-q", "--bare"], FETCH)?;
    }
    Ok(m)
}

/// Fetches every branch of `from` (a URL, or the operator's checkout) into the mirror's own branches.
/// `env` carries the token, never the argv.
pub fn fetch(home: &Home, mirror: &Path, from: &str, env: &[(String, String)]) -> Result<(), GitError> {
    git_env(home, mirror, &["fetch", "-q", "--prune", "--no-tags", from, "+refs/heads/*:refs/heads/*"], FETCH, env)
        .map(|_| ())
}

/// A ref's commit, if it exists.
pub fn rev(home: &Home, mirror: &Path, r: &str) -> Option<String> {
    let spec = format!("{r}^{{commit}}");
    git(home, mirror, &["rev-parse", "--verify", "-q", &spec], FETCH).ok().filter(|s| s.len() == 40)
}

/// Which of `commits` the mirror holds, read by one git process however many there are (fac-836).
pub fn present(home: &Home, mirror: &Path, commits: &[&str]) -> Result<std::collections::BTreeSet<String>, GitError> {
    if commits.is_empty() {
        return Ok(std::collections::BTreeSet::new());
    }
    let mut args = vec!["rev-list", "--no-walk", "--ignore-missing"];
    args.extend(commits.iter().filter(|c| !c.starts_with('-')));
    let held: Vec<String> = git(home, mirror, &args, FETCH)?.lines().map(str::to_owned).collect();
    let held_one = |c: &&&str| !c.is_empty() && held.iter().any(|h| h.starts_with(**c));
    Ok(commits.iter().filter(held_one).map(|c| (*c).to_owned()).collect())
}

/// A branch of the mirror, as one read of them all lists it.
pub struct Head {
    /// Its name as `git` shortens it.
    pub short: String,
    /// Its name under `refs/heads/`.
    pub name: String,
    /// The commit it points at, as [`rev`] reads it.
    pub commit: Option<String>,
}

/// Every branch of the mirror, in `git`'s order, in one read; none when it can't be read.
pub fn heads(home: &Home, mirror: &Path) -> Vec<Head> {
    let format =
        "--format=%(refname)%00%(refname:short)%00%(objecttype)%00%(objectname)%00%(*objecttype)%00%(*objectname)";
    let Ok(out) = git(home, mirror, &["for-each-ref", format, "refs/heads/"], FETCH) else { return Vec::new() };
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\0').collect();
            let name = f.first()?.strip_prefix("refs/heads/")?.to_owned();
            // A branch at a tag counts as the commit the tag points at, as `^{commit}` peels it.
            let commit = match (f.get(2), f.get(4)) {
                (Some(&"commit"), _) => f.get(3),
                (_, Some(&"commit")) => f.get(5),
                _ => None,
            };
            let commit = commit.filter(|c| c.len() == 40).map(|c| (*c).to_owned());
            Some(Head { short: (*f.get(1)?).to_owned(), name, commit })
        })
        .collect()
}

/// Whether `a` is an ancestor of `b` (or the same).
pub fn is_ancestor(home: &Home, mirror: &Path, a: &str, b: &str) -> bool {
    git(home, mirror, &["merge-base", "--is-ancestor", a, b], FETCH).is_ok()
}

/// Where `head` left `base`.
pub fn merge_base(home: &Home, mirror: &Path, a: &str, b: &str) -> Result<String, GitError> {
    git(home, mirror, &["merge-base", a, b], FETCH)
}

/// The files `head` changes against `fork`, and how many lines.
pub fn changed(home: &Home, mirror: &Path, fork: &str, head: &str) -> Result<(Vec<String>, u64), GitError> {
    let stats = numstat(home, mirror, fork, head)?;
    let lines = stats.iter().map(|s| s.added + s.removed).sum();
    Ok((stats.into_iter().map(|s| s.path).collect(), lines))
}

/// A file a diff changes, as git names it, unquoted, and its lines added and removed; a binary file's count none.
pub struct Stat {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

/// Each file `to` changes against `from`, a rename as a deletion and an addition, as git's numstat counts it.
pub fn numstat(home: &Home, mirror: &Path, from: &str, to: &str) -> Result<Vec<Stat>, GitError> {
    let out = git(home, mirror, &["diff", "--numstat", "-z", "--no-renames", from, to], FETCH)?;
    out.split('\0').filter(|e| !e.is_empty()).map(stat).collect()
}

// One `--numstat -z` entry, `added<TAB>removed<TAB>path`, a binary file's counts `-`.
fn stat(entry: &str) -> Result<Stat, GitError> {
    let mut parts = entry.splitn(3, '\t');
    let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(GitError::Refused(format!("git's numstat entry `{entry}` names no file")));
    };
    let count = |n: &str| n.parse().unwrap_or(0);
    Ok(Stat { path: path.to_owned(), added: count(added), removed: count(removed) })
}

/// The paths `to` changes against `from`, as git names them, unquoted; a rename is a deletion and
/// an addition (fac-159).
pub fn paths_changed(home: &Home, mirror: &Path, from: &str, to: &str) -> Result<Vec<String>, GitError> {
    let out = git(home, mirror, &["diff", "--name-only", "-z", "--no-renames", from, to], FETCH)?;
    Ok(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
}

/// What `head` makes of each file it changes against `fork`: its mode and blob, a deleted file's
/// zeros; a rename is a deletion and an addition (fac-95). Its paths are as git names them, unquoted.
pub fn contents(home: &Home, mirror: &Path, fork: &str, head: &str) -> Result<Contents, GitError> {
    let raw = git(home, mirror, &["diff", "--raw", "-z", "--no-renames", "--no-abbrev", fork, head], FETCH)?;
    let mut parts = raw.split('\0');
    let mut out = Contents::new();
    while let (Some(meta), Some(path)) = (parts.next(), parts.next()) {
        let f: Vec<&str> = meta.split_whitespace().collect();
        if let (Some(mode), Some(blob)) = (f.get(1), f.get(3)) {
            out.insert(path.to_owned(), format!("{mode} {blob}"));
        }
    }
    Ok(out)
}

/// What `commit` has of each of `paths`, as [`contents`] reads it: its mode and blob, a missing
/// one's zeros (fac-95).
pub fn contents_at(home: &Home, mirror: &Path, commit: &str, paths: &[&str]) -> Result<Contents, GitError> {
    let zeros = format!("000000 {}", "0".repeat(commit.len()));
    let mut out: Contents = paths.iter().map(|p| ((*p).to_owned(), zeros.clone())).collect();
    if paths.is_empty() {
        return Ok(out);
    }
    let mut args = vec!["--literal-pathspecs", "ls-tree", "-z", commit, "--"];
    args.extend_from_slice(paths);
    for entry in git(home, mirror, &args, FETCH)?.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let f: Vec<&str> = meta.split_whitespace().collect();
        if let (Some(mode), Some(blob), true) = (f.first(), f.get(2), out.contains_key(path)) {
            out.insert(path.to_owned(), format!("{mode} {blob}"));
        }
    }
    Ok(out)
}

/// Points `refs/mork/<name>` at a commit and writes it as a bundle: what a wall job takes
/// into a clone (4.2.2, 4.2.4). The ref's name is what the job fetches.
pub fn bundle_out(home: &Home, mirror: &Path, name: &str, commit: &str, out: &Path) -> Result<String, GitError> {
    let r = format!("refs/mork/{name}");
    git(home, mirror, &["update-ref", &r, commit], FETCH)?;
    let out_s = out.display().to_string();
    git(home, mirror, &["bundle", "create", "-q", &out_s, &r], FETCH)?;
    Ok(r)
}

/// Verifies a clone's bundle and fetches its one ref into `dest`; the commit it brought.
pub fn bundle_in(home: &Home, mirror: &Path, bundle: &Path, dest: &str) -> Result<String, GitError> {
    let b = bundle.display().to_string();
    git(home, mirror, &["bundle", "verify", "-q", &b], FETCH)?;
    let heads = git(home, mirror, &["bundle", "list-heads", &b], FETCH)?;
    let src = heads
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .ok_or_else(|| GitError::Refused("the bundle holds no ref".into()))?;
    let spec = format!("+{src}:{dest}");
    git(home, mirror, &["fetch", "-q", "--no-tags", &b, &spec], FETCH)?;
    rev(home, mirror, dest).ok_or_else(|| GitError::Refused(format!("{dest} isn't in the mirror after the fetch")))
}

/// Sets a ref (a card's head, kept after its clone goes).
pub fn set_ref(home: &Home, mirror: &Path, r: &str, commit: &str) -> Result<(), GitError> {
    git(home, mirror, &["update-ref", r, commit], FETCH).map(|_| ())
}

pub fn tree(home: &Home, mirror: &Path, commit: &str) -> Option<String> {
    let spec = format!("{commit}^{{tree}}");
    git(home, mirror, &["rev-parse", "--verify", "-q", &spec], FETCH).ok()
}

/// Reads the tree a PR head would have after integrating its destination.
pub(crate) fn integrated_tree(home: &Home, mirror: &Path, head: &str, base: &str) -> Option<String> {
    // The candidate leaves a head already behind its destination at the head.
    if is_ancestor(home, mirror, head, base) {
        return tree(home, mirror, head);
    }
    // The mirror must not run merge drivers from the machine's Git config outside the candidate wall.
    git_env(
        home,
        mirror,
        &["merge-tree", "--write-tree", "--no-messages", "--", head, base],
        FETCH,
        &[("GIT_CONFIG_NOSYSTEM".into(), "1".into()), ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into())],
    )
    .ok()
}

pub fn parents(home: &Home, mirror: &Path, commit: &str) -> Vec<String> {
    git(home, mirror, &["rev-list", "--parents", "-n", "1", commit], FETCH)
        .map(|o| o.split_whitespace().skip(1).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Pushes a commit to a branch of origin, never forced (4.10.1).
pub fn push(
    home: &Home,
    mirror: &Path,
    to: &str,
    commit: &str,
    branch: &str,
    env: &[(String, String)],
) -> Result<(), GitError> {
    let spec = format!("{commit}:refs/heads/{branch}");
    git_env(home, mirror, &["push", "-q", "--no-verify", to, &spec], FETCH, env).map(|_| ())
}

/// Where origin's branch is (`git ls-remote`).
pub fn ls_remote(
    home: &Home,
    mirror: &Path,
    from: &str,
    branch: &str,
    env: &[(String, String)],
) -> Result<Option<String>, GitError> {
    let r = format!("refs/heads/{branch}");
    let out = git_env(home, mirror, &["ls-remote", from, &r], FETCH, env)?;
    Ok(out.split_whitespace().next().map(str::to_owned))
}

/// The commits of `head` that none of `not` holds, newest first, each as its short hash and
/// subject; a ref the mirror lacks holds nothing, and a `head` it lacks has no commits (fac-171).
pub fn past(home: &Home, mirror: &Path, head: &str, not: &[String]) -> Result<Vec<String>, GitError> {
    if rev(home, mirror, head).is_none() {
        return Ok(Vec::new());
    }
    let mut args = vec!["log", "--format=%h %s", head, "--not"];
    args.extend(not.iter().filter(|r| rev(home, mirror, r).is_some()).map(String::as_str));
    Ok(git(home, mirror, &args, FETCH)?.lines().map(str::to_owned).collect())
}

/// Each file's change from `from` to `to`, a rename as a deletion and an addition: its path, its lines added and
/// removed, and its hunks from the first hunk header, or git's one line for a binary file.
pub fn file_diffs(home: &Home, mirror: &Path, from: &str, to: &str) -> Result<Vec<FileDiff>, GitError> {
    let stats = numstat(home, mirror, from, to)?;
    let flags = ["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", from, to];
    let patch = git(home, mirror, &flags, FETCH)?;
    let mut chunks: Vec<Vec<&str>> = Vec::new();
    for line in patch.lines() {
        match chunks.last_mut() {
            Some(chunk) if !line.starts_with("diff --git ") => chunk.push(line),
            _ => chunks.push(vec![line]),
        }
    }
    if stats.len() != chunks.len() {
        let why = format!("git listed {} changed files but printed {} patches", stats.len(), chunks.len());
        return Err(GitError::Refused(why));
    }
    let diff = |(s, chunk): (Stat, Vec<&str>)| FileDiff {
        patch: patch_of(&chunk),
        path: s.path,
        added: s.added,
        removed: s.removed,
    };
    Ok(stats.into_iter().zip(chunks).map(diff).collect())
}

// A file's patch as git prints it from its first hunk or binary line, after its mode change; with neither, every
// header line but those naming the file and its blobs, so a mode change or an empty file shows what git says.
fn patch_of(chunk: &[&str]) -> String {
    let at = chunk.iter().position(|l| l.starts_with("@@") || l.starts_with("Binary files ")).unwrap_or(chunk.len());
    let (header, body) = chunk.split_at(at);
    let naming = ["diff --git ", "index ", "--- ", "+++ "];
    let shown = |l: &&&str| {
        if body.is_empty() {
            !naming.iter().any(|n| l.starts_with(n))
        } else {
            l.starts_with("old mode ") || l.starts_with("new mode ")
        }
    };
    header.iter().filter(shown).chain(body).copied().collect::<Vec<_>>().join("\n")
}

/// Commit messages for the submission and push checks (3.8, 3.10.6): `to`'s
/// commits reachable from neither `from` nor `base`, so the base's merged-in history isn't checked.
pub fn messages(home: &Home, mirror: &Path, from: &str, to: &str, base: &str) -> Result<String, GitError> {
    git(home, mirror, &["log", "--format=%B", to, "--not", from, base], FETCH)
}

/// The kind and location of a known secret added by any commit in the range or its final diff.
pub fn added_secret(
    home: &Home,
    mirror: &Path,
    from: &str,
    to: &str,
    secrets: &crate::secrets::Secrets,
) -> Result<Option<String>, String> {
    let range = format!("{from}..{to}");
    let flags = ["--no-color", "--no-ext-diff", "--no-textconv", "--text", "--unified=0"];
    // A merge commit is diffed against each parent so additions in its resolution are checked.
    let mut log = vec!["log", "-p", "--diff-merges=separate", "--format=commit %H"];
    log.extend(flags);
    log.push(&range);
    let mut diff = vec!["diff"];
    diff.extend(flags);
    diff.extend([from, to]);
    for args in [log, diff] {
        let patch = git(home, mirror, &args, FETCH).map_err(|e| secrets.mask(&e.to_string()))?;
        if let Some(hit) = patch_secret(&patch, to, secrets) {
            return Ok(Some(hit));
        }
    }
    Ok(None)
}

// Within a hunk, `+++ x` adds the text `++ x`; only outside a hunk does it name a file.
fn patch_secret<'a>(patch: &'a str, mut commit: &'a str, secrets: &crate::secrets::Secrets) -> Option<String> {
    let mut file = "";
    let mut n = 0u64;
    let (mut old, mut new) = (0u64, 0u64);
    for l in patch.lines() {
        if old > 0 || new > 0 {
            match l.as_bytes().first() {
                Some(b'+') => {
                    if let Some(kind) = secrets.hit(&l[1..]) {
                        return Some(secrets.mask(&format!("{kind}, in {file}:{n} (commit {commit})")));
                    }
                    n += 1;
                    new = new.saturating_sub(1);
                }
                Some(b'-') => old = old.saturating_sub(1),
                Some(b'\\') => {}
                _ => {
                    n += 1;
                    old = old.saturating_sub(1);
                    new = new.saturating_sub(1);
                }
            }
        } else if let Some(at) = l.strip_prefix("commit ") {
            commit = at;
        } else if let Some(f) = l.strip_prefix("+++ ") {
            file = f.strip_prefix("b/").unwrap_or(f).trim_end_matches('\t');
        } else if let Some(h) = l.strip_prefix("@@ ") {
            // `@@ -a,b +c,d @@`: a missing count is 1.
            let side = |sign: char| -> (u64, u64) {
                let p = h.split_whitespace().find_map(|p| p.strip_prefix(sign)).unwrap_or("1");
                let mut it = p.split(',');
                let start = it.next().and_then(|x| x.parse().ok()).unwrap_or(1);
                (start, it.next().and_then(|x| x.parse().ok()).unwrap_or(1))
            };
            (n, new) = side('+');
            old = side('-').1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    // why: a failed fixture setup must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::secrets::Secrets;

    #[test]
    fn removed_credential_is_located_in_history_without_quoting_it() {
        let dir = std::env::temp_dir().join(format!("mork-test-secret-diff-{}", crate::random::salt().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let home = Home::new(dir.join("home"));
        let run = |args: &[&str]| git(&home, &dir, args, FETCH).unwrap();
        run(&["init", "-q"]);
        run(&["config", "user.name", "Example"]);
        run(&["config", "user.email", "example@example.invalid"]);
        run(&["commit", "--allow-empty", "-qm", "base"]);
        let base = run(&["rev-parse", "HEAD"]);
        let token = "synthetic-credential";
        let mut secrets = Secrets::default();
        secrets.add("a credential", token);
        std::fs::write(dir.join("fixture"), format!("first line\n++ {token}\n")).unwrap();
        run(&["add", "fixture"]);
        run(&["commit", "-qm", "add fixture"]);
        let added = run(&["rev-parse", "HEAD"]);
        run(&["rm", "fixture"]);
        run(&["commit", "-qm", "delete fixture"]);
        let head = run(&["rev-parse", "HEAD"]);
        assert_eq!(added_secret(&home, &dir, &added, &head, &secrets).unwrap(), None);
        let hit = added_secret(&home, &dir, &base, &head, &secrets).unwrap();
        assert_eq!(hit, Some(format!("a credential, in fixture:2 (commit {added})")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_patch_with_no_hunk_shows_what_git_prints_for_it() {
        let mode = ["diff --git a/run.sh b/run.sh", "old mode 100644", "new mode 100755"];
        assert_eq!(patch_of(&mode), "old mode 100644\nnew mode 100755");
        let empty = ["diff --git a/e b/e", "new file mode 100644", "index 0000000..e69de29"];
        assert_eq!(patch_of(&empty), "new file mode 100644");
        let gone = ["diff --git a/e b/e", "deleted file mode 100644", "index e69de29..0000000"];
        assert_eq!(patch_of(&gone), "deleted file mode 100644");
    }

    #[test]
    fn a_patch_with_hunks_starts_at_them_after_its_mode_change() {
        let both = ["diff --git a/x b/x", "old mode 100644", "new mode 100755", "index 1..2", "--- a/x", "+++ b/x"];
        let hunk = ["@@ -1 +1 @@", "--- removed", "+++ added"];
        assert_eq!(
            patch_of(&[&both[..], &hunk[..]].concat()),
            "old mode 100644\nnew mode 100755\n@@ -1 +1 @@\n--- removed\n+++ added"
        );
        let new = [
            "diff --git a/n b/n",
            "new file mode 100644",
            "index 0..1",
            "--- /dev/null",
            "+++ b/n",
            "@@ -0,0 +1 @@",
            "+hi",
        ];
        assert_eq!(patch_of(&new), "@@ -0,0 +1 @@\n+hi");
        let binary =
            ["diff --git a/b b/b", "new file mode 100644", "index 0..1", "Binary files /dev/null and b/b differ"];
        assert_eq!(patch_of(&binary), "Binary files /dev/null and b/b differ");
    }
}
