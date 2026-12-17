//! The mirrors (4.2.1): bare repositories the engine owns, never inside a wall.

use std::path::Path;
use std::time::Duration;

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

/// The files `head` changes against `fork`, as git names them, unquoted, and how many lines: a rename is a deletion
/// and an addition, and a binary file counts none.
pub fn changed(home: &Home, mirror: &Path, fork: &str, head: &str) -> Result<(Vec<String>, u64), GitError> {
    let out = git(home, mirror, &["diff", "--numstat", "-z", "--no-renames", fork, head], FETCH)?;
    let (mut files, mut lines) = (Vec::new(), 0u64);
    // Each entry is `added<TAB>removed<TAB>path`, a binary file's counts `-`.
    for entry in out.split('\0').filter(|e| !e.is_empty()) {
        let mut parts = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(GitError::Refused(format!("git's numstat entry `{entry}` names no file")));
        };
        lines += added.parse::<u64>().unwrap_or(0) + removed.parse::<u64>().unwrap_or(0);
        files.push(path.to_owned());
    }
    Ok((files, lines))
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

/// A blob's bytes, as committed.
pub fn blob(home: &Home, mirror: &Path, id: &str) -> Result<Vec<u8>, GitError> {
    super::run(Some(home), mirror, &["cat-file", "blob", id], FETCH, &[])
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

// Runs `git merge-tree --write-tree` in the mirror, its raw exit status kept for conflict detection.
fn merge_tree(home: &Home, mirror: &Path, flags: &[&str], head: &str, base: &str) -> Option<std::process::Output> {
    // The mirror must not run merge drivers from the machine's Git config outside the candidate wall.
    let env = [("GIT_CONFIG_NOSYSTEM".into(), "1".into()), ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into())];
    let mut args = vec!["merge-tree", "--write-tree"];
    args.extend_from_slice(flags);
    args.extend(["--", head, base]);
    super::run_output(Some(home), mirror, &args, FETCH, &env).ok()
}

/// Reads the tree a PR head would have after integrating its destination.
pub(crate) fn integrated_tree(home: &Home, mirror: &Path, head: &str, base: &str) -> Option<String> {
    // The candidate leaves a head already behind its destination at the head.
    if is_ancestor(home, mirror, head, base) {
        return tree(home, mirror, head);
    }
    let out = merge_tree(home, mirror, &["--no-messages"], head, base)?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Conflicted file paths when integrating `base` into `head`, or `None` when the merge is clean
/// or cannot be computed.
pub(crate) fn merge_conflicts(home: &Home, mirror: &Path, head: &str, base: &str) -> Option<Vec<String>> {
    if is_ancestor(home, mirror, base, head) {
        return None;
    }
    let out = merge_tree(home, mirror, &["--name-only", "--no-messages", "-z"], head, base)?;
    if out.status.code() != Some(1) {
        return None;
    }
    super::parse_merge_tree(&String::from_utf8_lossy(&out.stdout), true).map(|(_, files)| files)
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

/// Commit hashes (abbreviated) and messages for the submission and push checks (3.8, 3.10.6): `to`'s
/// commits reachable from neither `from` nor `base`, so the base's merged-in history isn't checked.
pub fn messages(
    home: &Home,
    mirror: &Path,
    from: &str,
    to: &str,
    base: &str,
) -> Result<Vec<(String, String)>, GitError> {
    let out = git(home, mirror, &["log", "--format=%x00%h%n%B", to, "--not", from, base], FETCH)?;
    Ok(mork_core::internals::split_log(&out))
}

/// Locates the first opening or closing Git conflict marker in the commit's tracked text.
pub fn conflict_marker(home: &Home, mirror: &Path, commit: &str) -> Result<Option<String>, GitError> {
    let args = [
        "grep",
        "-I",
        "-n",
        "-z",
        "-m",
        "1",
        "-o",
        "-E",
        "--no-color",
        "--no-textconv",
        "--full-name",
        "-e",
        "^(<{7,}|>{7,})([[:space:]]|$)",
        commit,
        "--",
    ];
    let out = super::run_output(Some(home), mirror, &args, FETCH, &[])?;
    if out.status.code() == Some(1) && out.stderr.is_empty() {
        return Ok(None);
    }
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(GitError::Failed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fields = text.split('\0');
    let location = fields.next().and_then(|path| path.strip_prefix(commit)?.strip_prefix(':')).zip(fields.next());
    let (path, line) =
        location.ok_or_else(|| GitError::Refused("git grep returned no conflict marker location".into()))?;
    Ok(Some(format!("{path}:{line}")))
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

fn patch_secret<'a>(patch: &'a str, commit: &'a str, secrets: &'a crate::secrets::Secrets) -> Option<String> {
    let multi = secrets.multi_line();
    let mut scan = Scan { secrets, multi, commit, file: "", n: 0, old: 0, new: 0, run: None };
    for l in patch.lines() {
        if let Some(hit) = scan.line(l) {
            return Some(hit);
        }
    }
    scan.end_run()
}

// A patch read line by line: the commit and file its hunk is of, the new side's line, each side's lines
// left in the hunk, and the run of consecutive added lines with the line it starts on.
struct Scan<'a> {
    secrets: &'a crate::secrets::Secrets,
    multi: Vec<(&'a str, String)>,
    commit: &'a str,
    file: &'a str,
    n: u64,
    old: u64,
    new: u64,
    run: Option<(u64, String)>,
}

impl<'a> Scan<'a> {
    // Within a hunk, `+++ x` adds the text `++ x`; only outside a hunk does it name a file.
    fn line(&mut self, l: &'a str) -> Option<String> {
        let in_hunk = self.old > 0 || self.new > 0;
        if in_hunk && let Some(text) = l.strip_prefix('+') {
            return self.added(text);
        }
        if let Some(hit) = self.end_run() {
            return Some(hit);
        }
        if in_hunk {
            match l.as_bytes().first() {
                Some(b'-') => self.old = self.old.saturating_sub(1),
                Some(b'\\') => {}
                _ => {
                    self.n += 1;
                    self.old = self.old.saturating_sub(1);
                    self.new = self.new.saturating_sub(1);
                }
            }
        } else if let Some(at) = l.strip_prefix("commit ") {
            self.commit = at;
        } else if let Some(f) = l.strip_prefix("+++ ") {
            self.file = f.strip_prefix("b/").unwrap_or(f).trim_end_matches('\t');
        } else if let Some(h) = l.strip_prefix("@@ ") {
            self.hunk(h);
        }
        None
    }

    // `str::lines` drops a CRLF line's `\r`, so a run joined with `\n` spells a value read the same way.
    fn added(&mut self, text: &str) -> Option<String> {
        if let Some(kind) = self.secrets.hit(text) {
            return Some(self.found(kind, self.n));
        }
        if !self.multi.is_empty() {
            match &mut self.run {
                Some((_, run)) => {
                    run.push('\n');
                    run.push_str(text);
                }
                None => self.run = Some((self.n, text.to_owned())),
            }
        }
        self.n += 1;
        self.new = self.new.saturating_sub(1);
        None
    }

    // The first multi-line secret the ended run spells, at the line where it starts.
    fn end_run(&mut self) -> Option<String> {
        let (first, run) = self.run.take()?;
        let (kind, at) = self.multi.iter().find_map(|(k, v)| run.find(v.as_str()).map(|at| (*k, at)))?;
        Some(self.found(kind, first + run[..at].matches('\n').count() as u64))
    }

    fn found(&self, kind: &str, line: u64) -> String {
        self.secrets.mask(&format!("{kind}, in {}:{line} (commit {})", self.file, self.commit))
    }

    // `@@ -a,b +c,d @@`: a missing count is 1.
    fn hunk(&mut self, h: &str) {
        let side = |sign: char| -> (u64, u64) {
            let p = h.split_whitespace().find_map(|p| p.strip_prefix(sign)).unwrap_or("1");
            let mut it = p.split(',');
            let start = it.next().and_then(|x| x.parse().ok()).unwrap_or(1);
            (start, it.next().and_then(|x| x.parse().ok()).unwrap_or(1))
        };
        (self.n, self.new) = side('+');
        self.old = side('-').1;
    }
}

#[cfg(test)]
mod tests {
    // why: a failed fixture setup must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::secrets::Secrets;

    #[test]
    fn finds_conflict_marker_locations_in_the_captured_commit() {
        let dir = std::env::temp_dir().join(format!("conflict-markers-{}", crate::random::salt().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let home = Home::new(dir.join("home"));
        let run = |args: &[&str]| git(&home, &dir, args, FETCH).unwrap();
        run(&["init", "-q"]);
        run(&["config", "user.name", "Example"]);
        run(&["config", "user.email", "example@example.invalid"]);
        let path = "notes: draft.md";
        std::fs::write(dir.join(path), "Heading\n=======\n").unwrap();
        std::fs::write(dir.join("binary"), b"\0\n<<<<<<< HEAD\n").unwrap();
        run(&["add", path, "binary"]);
        run(&["commit", "-qm", "base"]);
        let base = run(&["rev-parse", "HEAD"]);
        for line in ["<<<<<<< HEAD", ">>>>>>> other"] {
            std::fs::write(dir.join(path), format!("Heading\n=======\n{line}\n")).unwrap();
            run(&["commit", "-qam", "unresolved"]);
            let head = run(&["rev-parse", "HEAD"]);
            assert_eq!(conflict_marker(&home, &dir, &head).unwrap(), Some(format!("{path}:3")));
            assert_eq!(conflict_marker(&home, &dir, &base).unwrap(), None);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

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

    // fac-968: a known multi-line secret added as consecutive lines is located where it starts, whatever
    // their line ends; split by an unchanged line, neither run spells it.
    #[test]
    fn multi_line_secret_is_located_where_its_added_lines_start() {
        let lines = ["-----BEGIN TEST KEY-----", "line-one-of-the-test-key", "-----END TEST KEY-----"];
        let head = "commit abc\ndiff --git a/key.pem b/key.pem\nnew file mode 100644\n--- /dev/null\n+++ b/key.pem\n";
        let added = |end: &str| {
            let body: String = ["header line"].iter().chain(&lines).map(|l| format!("+{l}{end}\n")).collect();
            format!("{head}@@ -0,0 +1,4 @@\n{body}")
        };
        let hit = Some("a credential, in key.pem:2 (commit abc)".to_owned());
        for (value_end, patch_end) in [("\n", "\r"), ("\r\n", ""), ("\n", "")] {
            let mut secrets = Secrets::default();
            secrets.add("a credential", &lines.join(value_end));
            assert_eq!(patch_secret(&added(patch_end), "x", &secrets), hit, "{value_end:?} {patch_end:?}");
        }
        let mut secrets = Secrets::default();
        secrets.add("a credential", &lines.join("\n"));
        let split = format!(
            "{head}@@ -0,0 +1,2 @@\n+header line\n+{}\n@@ -1,0 +4,2 @@\n+{}\n+{}\n",
            lines[0], lines[1], lines[2]
        );
        assert_eq!(patch_secret(&split, "x", &secrets), None);
    }

    #[test]
    fn merge_conflicts_reports_real_conflicts_and_ignores_clean_or_ancestor_bases() {
        let dir = std::env::temp_dir().join(format!("mork-test-merge-conflicts-{}", crate::random::salt().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let home = Home::new(dir.join("home"));
        let run = |args: &[&str]| git(&home, &dir, args, FETCH).unwrap();
        run(&["init", "-q"]);
        run(&["config", "user.name", "Example"]);
        run(&["config", "user.email", "example@example.invalid"]);
        std::fs::write(dir.join("shared.txt"), "base\n").unwrap();
        std::fs::write(dir.join("other.txt"), "other\n").unwrap();
        run(&["add", "shared.txt", "other.txt"]);
        run(&["commit", "-qm", "base"]);
        let base1 = run(&["rev-parse", "HEAD"]);
        run(&["checkout", "-qb", "feature"]);
        std::fs::write(dir.join("shared.txt"), "feature\n").unwrap();
        run(&["add", "shared.txt"]);
        run(&["commit", "-qm", "feature change"]);
        let head = run(&["rev-parse", "HEAD"]);
        run(&["checkout", "-q", &base1]);
        std::fs::write(dir.join("other.txt"), "clean base change\n").unwrap();
        run(&["add", "other.txt"]);
        run(&["commit", "-qm", "clean base"]);
        let base_clean = run(&["rev-parse", "HEAD"]);
        std::fs::write(dir.join("shared.txt"), "conflicting base change\n").unwrap();
        run(&["add", "shared.txt"]);
        run(&["commit", "-qm", "conflicting base"]);
        let base_conflict = run(&["rev-parse", "HEAD"]);

        assert_eq!(merge_conflicts(&home, &dir, &head, &base1), None);
        assert_eq!(merge_conflicts(&home, &dir, &head, &base_clean), None);
        assert_eq!(merge_conflicts(&home, &dir, &head, &base_conflict), Some(vec!["shared.txt".to_owned()]));
        assert_eq!(merge_conflicts(&home, &dir, &head, "0000000000000000000000000000000000000000"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parse_merge_tree_handles_clean_conflicted_and_invalid_output() {
        let oid = "a".repeat(40);
        assert_eq!(crate::git::parse_merge_tree(&format!("{oid}\0"), false), Some((oid.clone(), Vec::new())));
        let raw = format!("{oid}\0b.rs\0a.rs\0a.rs\0\0CONFLICT\0msg\0");
        assert_eq!(crate::git::parse_merge_tree(&raw, true), Some((oid, vec!["a.rs".into(), "b.rs".into()])));
        assert_eq!(crate::git::parse_merge_tree("not-an-oid\0", false), None);
    }
}
