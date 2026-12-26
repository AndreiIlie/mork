//! A finding's line is counted through a regular file opened beneath its clone (4.8.2), so a link cannot
//! redirect the read. An empty file has line 1, and `./a/../b.ts` is read as `b.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::git::mirror;
use crate::paths::Home;

fn normal(file: &str) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for c in Path::new(file).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(format!("{file} leaves the clone"));
                }
            }
            Component::RootDir | Component::Prefix(_) => return Err(format!("{file} isn't a path inside the clone")),
        }
    }
    if out.as_os_str().is_empty() {
        return Err("the finding names no file".into());
    }
    Ok(out)
}

/// Locates one finding: its path as read, or why not.
pub fn locate(clone: &Path, file: &str, line: i64) -> Result<String, String> {
    let rel = normal(file)?;
    let file = mork_sys::open_beneath(clone, &rel).map_err(|e| {
        let why = if mork_sys::not_followed(&e) {
            "is reached through a link or a non-directory component"
        } else if e.kind() == std::io::ErrorKind::NotFound {
            "isn't in the clone"
        } else {
            "isn't a file"
        };
        format!("{} {why}", rel.display())
    })?;
    let meta = file.metadata().map_err(|e| format!("{}: {e}", rel.display()))?;
    if meta.is_dir() {
        return Err(format!("{} is a folder", rel.display()));
    }
    if !meta.is_file() {
        return Err(format!("{} isn't a file", rel.display()));
    }
    within(&rel.display().to_string(), file, line)
}

fn within(rel: &str, file: impl Read, line: i64) -> Result<String, String> {
    let lines = lines(file, line).map_err(|e| format!("{rel}: {e}"))?;
    if line < 1 || line > lines {
        return Err(format!("{rel}:{line} isn't a line: the file has {lines}"));
    }
    Ok(rel.to_owned())
}

/// As [`locate`], for each finding of checks that ran in a container: in the files of `commit` as Mork's own repository
/// holds them, since the clone they ran in is its builder's.
pub fn in_commit(home: &Home, mirror: &Path, commit: &str, places: &[(&str, i64)]) -> Vec<Result<String, String>> {
    let named: Vec<_> = places.iter().map(|(file, _)| normal(file).map(|p| p.display().to_string())).collect();
    let paths: BTreeSet<&str> = named.iter().flatten().map(String::as_str).collect();
    let paths: Vec<&str> = paths.into_iter().collect();
    let held = mirror::contents_at(home, mirror, commit, &paths).map_err(|e| e.to_string());
    let file = |rel: &str| {
        let entry = held.as_ref().map_err(Clone::clone)?.get(rel).map_or("", String::as_str);
        match entry.split_once(' ') {
            Some(("100644" | "100755", blob)) => mirror::blob(home, mirror, blob).map_err(|e| e.to_string()),
            Some(("000000", _)) | None => Err(format!("{rel} isn't in the commit")),
            Some(("040000", _)) => Err(format!("{rel} is a folder")),
            Some(_) => Err(format!("{rel} isn't a file")),
        }
    };
    let files: BTreeMap<&str, Result<Vec<u8>, String>> = paths.iter().map(|rel| (*rel, file(rel))).collect();
    let at = |(rel, (_, line)): (Result<String, String>, &(&str, i64))| {
        let rel = rel?;
        let bytes = files.get(rel.as_str()).ok_or("it wasn't read")?.as_ref().map_err(Clone::clone)?;
        within(&rel, bytes.as_slice(), *line)
    };
    named.iter().cloned().zip(places).map(at).collect()
}

// The file's line count, or `want` once it is reached: read in fixed chunks, never whole.
fn lines(mut file: impl Read, want: i64) -> std::io::Result<i64> {
    let mut chunk = [0u8; 64 * 1024];
    let (mut count, mut open) = (0i64, false);
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        for b in &chunk[..n] {
            if !open {
                count = count.saturating_add(1);
                if count >= want && want >= 1 {
                    return Ok(count);
                }
            }
            open = *b != b'\n';
        }
    }
    Ok(count.max(1))
}
