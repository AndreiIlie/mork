//! Findings located in a clone (4.8.2): the file is there, reached without leaving the clone (a symlink out is
//! refused), is a regular file, and the line exists (an empty file has line 1); `./a/../b.ts` is read as `b.ts`.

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
    let root = clone.canonicalize().map_err(|e| format!("the clone: {e}"))?;
    let full = root.join(&rel);
    let real = full.canonicalize().map_err(|_| format!("{} isn't in the clone", rel.display()))?;
    if !real.starts_with(&root) {
        return Err(format!("{} leads out of the clone", rel.display()));
    }
    if real.is_dir() {
        return Err(format!("{} is a folder", rel.display()));
    }
    // A FIFO or a device would block or never end: only a regular file has lines to count.
    if !real.is_file() {
        return Err(format!("{} isn't a file", rel.display()));
    }
    let lines = lines(&real, line).map_err(|e| format!("{}: {e}", rel.display()))?;
    if line < 1 || line > lines {
        return Err(format!("{}:{line} isn't a line: the file has {lines}", rel.display()));
    }
    Ok(rel.display().to_string())
}

// The file's line count, or `want` once it is reached: read in fixed chunks, never whole.
fn lines(path: &Path, want: i64) -> std::io::Result<i64> {
    let mut file = std::fs::File::open(path)?;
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

#[cfg(test)]
mod tests {
    use super::locate;

    fn clone_with(tag: &str, text: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mork-locate-{tag}-{}", crate::random::uuid()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), text).unwrap();
        dir
    }

    #[test]
    fn a_line_is_located_within_the_file_and_refused_past_its_end() {
        let dir = clone_with("lines", b"one\ntwo\nthree\n");
        assert_eq!(locate(&dir, "./sub/../a.txt", 1), Ok("a.txt".into()));
        assert_eq!(locate(&dir, "a.txt", 3), Ok("a.txt".into()));
        assert_eq!(locate(&dir, "a.txt", 4), Err("a.txt:4 isn't a line: the file has 3".into()));
        assert_eq!(locate(&dir, "a.txt", 0), Err("a.txt:0 isn't a line: the file has 3".into()));
        std::fs::write(dir.join("a.txt"), b"one\ntwo").unwrap();
        assert_eq!(locate(&dir, "a.txt", 2), Ok("a.txt".into()));
        assert_eq!(locate(&dir, "a.txt", 3), Err("a.txt:3 isn't a line: the file has 2".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_empty_file_has_line_one() {
        let dir = clone_with("empty", b"");
        assert_eq!(locate(&dir, "a.txt", 1), Ok("a.txt".into()));
        assert_eq!(locate(&dir, "a.txt", 2), Err("a.txt:2 isn't a line: the file has 1".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_and_a_non_regular_file_are_refused() {
        let dir = clone_with("kinds", b"one\n");
        std::os::unix::fs::symlink("/dev/null", dir.join("null")).unwrap();
        assert_eq!(locate(&dir, "sub", 1), Err("sub is a folder".into()));
        assert_eq!(locate(&dir, "null", 1), Err("null leads out of the clone".into()));
        let socket = std::os::unix::net::UnixListener::bind(dir.join("sock")).unwrap();
        assert_eq!(locate(&dir, "sock", 1), Err("sock isn't a file".into()));
        drop(socket);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
