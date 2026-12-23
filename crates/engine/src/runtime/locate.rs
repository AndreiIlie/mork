//! A finding's line is counted through a regular file opened beneath its clone (4.8.2), so a link cannot
//! redirect the read. An empty file has line 1, and `./a/../b.ts` is read as `b.ts`.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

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
    let lines = lines(file, line).map_err(|e| format!("{}: {e}", rel.display()))?;
    if line < 1 || line > lines {
        return Err(format!("{}:{line} isn't a line: the file has {lines}", rel.display()));
    }
    Ok(rel.display().to_string())
}

// The file's line count, or `want` once it is reached: read in fixed chunks, never whole.
fn lines(mut file: File, want: i64) -> std::io::Result<i64> {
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
