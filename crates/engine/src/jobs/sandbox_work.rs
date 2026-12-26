//! What goes between a sandbox's clone and the host: its builder's commits and status, the files the host has for the
//! builder, and at the end whatever was never captured. Git runs on that clone only inside the sandbox.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Value, json};

use super::launch;
use super::sandbox::{COPY, Owned, Sbx, host_env};
use super::work::dirty_paths;

// A commit made while the status is read has it read again, so both are of one head.
const STATUS: &str = r#"cd "$1" || exit 1
s=$(mktemp) && trap 'rm -f "$s"' EXIT || exit 1
while :; do
  h=$(git rev-parse --verify -q HEAD)
  git status --porcelain=v1 -z --untracked-files=all > "$s" || exit 1
  [ "$h" = "$(git rev-parse --verify -q HEAD)" ] && break
done
n=0
if [ -n "$h" ] && [ "$h" != "$2" ]; then n=$(git rev-list --count "$2..$h") || exit 1; fi
printf '%s\0%s\0%s\0' "$(git symbolic-ref -q --short HEAD)" "$h" "$n"
cat "$s""#;
const BUNDLE: &str = r#"cd "$1" && git update-ref refs/mork/out "$2" && git bundle create -q - refs/mork/out "^$3""#;
/// The variable that names the folder `KEEP` packs a clone's commits and changes in: `sandbox` without it.
pub(super) const KEEP_AS: &str = "MORK_KEEP_AS";
/// Packs what a clone still holds: `$1` is the clone, and the rest commits the host already has.
pub(super) const KEEP: &str = r#"umask 077
d=$(mktemp -d) && trap 'rm -rf "$d"' EXIT && cd "$1" && shift && mkdir "$d/all" || exit 1
if [ -d .git/mork/handoff ]; then cp -RP .git/mork/handoff/. "$d/all/" || exit 1; fi
o=${MORK_KEEP_AS:-sandbox}; if [ -e "$d/all/$o" ]; then o=$o.mork; fi
mkdir "$d/all/$o" || exit 1
not=
for c in "$@"; do if git cat-file -e "$c^{commit}" 2>/dev/null; then not="$not ^$c"; fi; done
n=$(git rev-list --count HEAD --branches $not) || exit 1
if [ "$n" -gt 0 ]; then git bundle create -q "$d/all/$o/commits.bundle" HEAD --branches $not || exit 1; fi
i=$(git rev-parse --git-path index)
if [ -e "$i" ]; then cp "$i" "$d/index" || exit 1; fi
GIT_INDEX_FILE="$d/index" git add -A || exit 1
GIT_INDEX_FILE="$d/index" git diff --cached --binary HEAD > "$d/all/$o/changes.patch" || exit 1
[ -s "$d/all/$o/changes.patch" ] || rm "$d/all/$o/changes.patch"
rmdir "$d/all/$o" 2>/dev/null
chmod -R u+rwX "$d/all" && tar -cf - -C "$d/all" ."#;
const UNPACK: &str = r#"cd "$1" && umask 022 && tar -xf -"#;

/// Where the host leaves files for a sandbox's clone, by their paths in it, until its next start brings them in.
pub fn inbox(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.in"))
}

impl Sbx<'_> {
    /// Writes what a captured clone's job writes: `status.json`, and `out.bundle` with the commits past `past` up to
    /// the head it names. `started` in the status says that Docker had stopped the sandbox.
    pub fn capture(&self, own: Owned<'_>, past: &str, io: &Path) -> Result<Value, String> {
        let started = self.awake(own)?;
        let read = self.run(&["exec", own.name, "sh", "-c", STATUS, "sh", own.source, past], COPY)?;
        let mut parts = read.splitn(4, '\0');
        let mut next = || parts.next().ok_or("the sandbox's status is cut short");
        let (branch, head, ahead, rest) = (next()?, next()?, next()?, next()?);
        let ahead: usize = ahead.parse().map_err(|_| "the sandbox's status names no number of commits")?;
        let head = Some(head).filter(|h| matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit()));
        let bundled = head.filter(|_| ahead > 0);
        if let Some(head) = bundled {
            let args = ["exec", own.name, "sh", "-c", BUNDLE, "sh", own.source, head, past];
            self.to_file(&args, &io.join("out.bundle"))?;
        }
        let dirty = dirty_paths(rest);
        let clean = dirty.is_empty();
        Ok(json!({
            "branch": branch, "head": head, "clean": clean, "dirty": dirty, "bundle": bundled.is_some(), "started": started,
        }))
    }

    /// Unpacks into the new folder `into` the builder's handoff, its commits that hold none of `known`, and its
    /// uncommitted changes; false when Docker no longer has the sandbox.
    pub fn keep(&self, own: Owned<'_>, known: &[&str], into: &Path) -> Result<bool, String> {
        self.running()?;
        if !self.listed(own.name)? {
            return Ok(false);
        }
        self.awake(own)?;
        let packed = into.with_extension("tar");
        let mut args = vec!["exec", own.name, "sh", "-c", KEEP, "sh", own.source];
        args.extend(known);
        let read = self.to_file(&args, &packed).and_then(|()| unpack(self.home, &packed, into));
        let _ = std::fs::remove_file(&packed);
        read.map(|()| true)
    }

    fn to_file(&self, args: &[&str], file: &Path) -> Result<(), String> {
        let out = File::create(file).map_err(|e| format!("{}: {e}", file.display()))?;
        self.piped(args, COPY, Stdio::null(), out.into()).map(|_| ())
    }

    /// Brings the files left in the sandbox's [`inbox`] into its clone.
    pub fn deliver(&self, own: Owned<'_>) -> Result<(), String> {
        let folder = crate::paths::Home::new(self.home).sandboxes();
        let left = inbox(&folder, own.name);
        let taken = left.with_extension("taken");
        let words = |e: io::Error| format!("{}: {e}", left.display());
        // What an earlier start took and never finished goes first, then what came since.
        for _ in 0..2 {
            if !taken.exists() {
                if !left.exists() {
                    return Ok(());
                }
                std::fs::rename(&left, &taken).map_err(words)?;
            }
            if taken.join(".git/mork").is_dir() {
                let packed = tar(self.home, &["-cf", "-", "-C", &taken.display().to_string(), ".git/mork"])?;
                let args = ["exec", "-i", own.name, "sh", "-c", UNPACK, "sh", own.source];
                self.fed(&args, COPY, super::sandbox::piped(packed)?)?;
            }
            std::fs::remove_dir_all(&taken).map_err(words)?;
        }
        Ok(())
    }
}

/// Unpacks a pack that came from a seat's clone into the new folder `into`. GNU tar neither leaves the folder it unpacks
/// into nor follows a link it made there.
pub fn unpack(home: &Path, packed: &Path, into: &Path) -> Result<(), String> {
    let words = |e: io::Error| format!("{}: {e}", into.display());
    std::fs::create_dir_all(into).map_err(words)?;
    let (from, to) = (packed.display().to_string(), into.display().to_string());
    tar(home, &["--no-same-owner", "--no-same-permissions", "-xf", &from, "-C", &to]).map(|_| ())
}

fn tar(home: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let argv: Vec<&str> = std::iter::once("tar").chain(args.iter().copied()).collect();
    let env: Vec<(String, String)> = host_env().into_iter().collect();
    let out = launch::short_clean(home, &argv, Path::new("/"), COPY, &env, Stdio::null(), Stdio::piped())
        .map_err(|e| format!("tar couldn't run: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(format!("tar failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
}
