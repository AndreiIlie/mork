//! The door's file reads on this machine (fac-1): bounded, with no symlink followed anywhere on the path.
//! A remote target's are `door_ssh`'s `stat` and `dd`, their bytes shaped here alike.

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use mork_types::door::FILE_GET_MAX;
use mork_types::door_plan::Ran;

fn failed(words: String) -> Ran {
    Ran { exit: Some(1), stderr: words, ..Ran::default() }
}

fn file_result(path: &str, result: io::Result<Ran>) -> Ran {
    result.unwrap_or_else(|e| failed(format!("{path}: {e}")))
}

fn regular_metadata(f: &File) -> io::Result<Metadata> {
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(m)
}

fn read_bytes(reader: impl Read, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(max).read_to_end(&mut buf)?;
    Ok(buf)
}

// No symlink at any part of the path, the root's own included; no `..`; a regular file only.
pub(super) fn read_beneath(root: &str, path: &str, max: usize) -> Ran {
    let read = || {
        let f = mork_sys::open_beneath_no_symlinks(Path::new(root), Path::new(path))?;
        regular_metadata(&f)?;
        read_prefix(f, max)
    };
    file_result(path, read())
}

fn read_prefix(reader: impl Read, max: usize) -> io::Result<Ran> {
    let mut buf = read_bytes(reader, (max as u64).saturating_add(1))?;
    let truncated = buf.len() > max;
    buf.truncate(max);
    Ok(Ran { exit: Some(0), stdout: String::from_utf8_lossy(&buf).into_owned(), truncated, ..Ran::default() })
}

// As `read_beneath`, the whole file copied to `into`; one over the cap is refused unread.
pub(super) fn get_beneath(root: &str, path: &str, into: &Path) -> Ran {
    let f = match mork_sys::open_beneath_no_symlinks(Path::new(root), Path::new(path)) {
        Ok(f) => f,
        Err(e) => return failed(format!("{path}: {e}")),
    };
    match f.metadata() {
        Ok(m) if !m.is_file() => return failed(format!("{path}: not a regular file")),
        Ok(m) if m.len() > FILE_GET_MAX => return over(path),
        Ok(_) => {}
        Err(e) => return failed(format!("{path}: {e}")),
    }
    let mut buf = Vec::new();
    if let Err(e) = f.take(FILE_GET_MAX + 1).read_to_end(&mut buf) {
        return failed(format!("{path}: {e}"));
    }
    deliver(path, &buf, into)
}

fn over(path: &str) -> Ran {
    failed(format!("{path}: over file.get's {} MB: refused, never cut", FILE_GET_MAX >> 20))
}

// A file's bytes, read whole, written to `into` as a new file: one there already, or a symlink
// planted in its place, is never written through. Answers where it went and its size.
pub(super) fn deliver(path: &str, bytes: &[u8], into: &Path) -> Ran {
    use std::os::unix::fs::OpenOptionsExt;
    // Read one byte past the cap: it grew past it as it was read.
    if bytes.len() as u64 > FILE_GET_MAX {
        return over(path);
    }
    // `create_new` is `O_EXCL`: a symlink at `into` fails the open, never followed.
    let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(into) {
        Ok(f) => f,
        Err(e) => return failed(format!("{path}: the copy can't be written to its destination: {e}")),
    };
    if let Err(e) = f.write_all(bytes) {
        let _ = std::fs::remove_file(into);
        return failed(format!("{path}: the copy can't be written to its destination: {e}"));
    }
    let answer = serde_json::json!({"file": into.display().to_string(), "size": bytes.len()});
    Ran { exit: Some(0), stdout: answer.to_string(), ..Ran::default() }
}

// Read from its end: at most `max` bytes, whatever the log's size. No symlink on its path is
// followed, its folders' included.
pub(super) fn tail(path: &str, lines: u64, max: usize) -> Ran {
    let read = || {
        let f = mork_sys::open_no_symlinks(Path::new(path))?;
        let len = regular_metadata(&f)?.len();
        read_tail(f, len, lines, max)
    };
    file_result(path, read())
}

fn read_tail(mut reader: impl Read + Seek, len: u64, lines: u64, max: usize) -> io::Result<Ran> {
    let from = len.saturating_sub(max as u64);
    reader.seek(SeekFrom::Start(from.saturating_sub(1)))?;
    let mut boundary = [0];
    if from > 0 {
        reader.read_exact(&mut boundary)?;
    }
    let buf = read_bytes(reader, max as u64)?;
    Ok(last_lines(&buf, (from > 0).then_some(boundary[0]), lines))
}

/// A log's last `lines` lines within `buf`. `before` is the byte just outside the read window, if any.
pub(super) fn last_lines(buf: &[u8], before: Option<u8>, lines: u64) -> Ran {
    let text = String::from_utf8_lossy(buf);
    let partial = before.is_some_and(|byte| byte != b'\n');
    let all: Vec<&str> = text.lines().skip(usize::from(partial)).collect();
    let n = usize::try_from(lines).unwrap_or(usize::MAX);
    let keep = &all[all.len().saturating_sub(n)..];
    // Fewer lines than asked, with more before them: cut at the byte bound.
    let truncated = keep.len() < n && before.is_some();
    Ran { exit: Some(0), stdout: keep.join("\n"), truncated, ..Ran::default() }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    struct BrokenReader {
        first: Cursor<&'static [u8]>,
        seek_error: bool,
    }

    impl Read for BrokenReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.first.read(buf)? {
                0 => Err(io::Error::other("read failed")),
                n => Ok(n),
            }
        }
    }

    impl Seek for BrokenReader {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            if self.seek_error { Err(io::Error::other("seek failed")) } else { self.first.seek(pos) }
        }
    }

    #[test]
    fn a_door_read_or_tail_reports_io_failure_without_partial_stdout() {
        let reader = |seek_error| BrokenReader { first: Cursor::new(b"abc"), seek_error };
        for (result, words) in [
            (read_prefix(reader(false), 5), "read failed"),
            (read_tail(reader(false), 3, 10, 5), "read failed"),
            (read_tail(reader(true), 3, 10, 5), "seek failed"),
        ] {
            let ran = file_result("file", result);
            assert_eq!(ran.exit, Some(1));
            assert_eq!(ran.stderr, format!("file: {words}"));
            assert!(ran.stdout.is_empty());
        }
    }

    #[test]
    fn local_tail_distinguishes_a_line_boundary_from_a_partial_line() -> io::Result<()> {
        let bytes = b"old\nfirst\nlast\n";
        for (max, expected) in [(11, "first\nlast"), (10, "last")] {
            let ran = read_tail(Cursor::new(bytes), bytes.len() as u64, 3, max)?;
            assert_eq!(ran.stdout, expected);
            assert!(ran.truncated);
        }
        Ok(())
    }

    #[test]
    fn a_configured_root_of_slash_reads_a_regular_file_without_following_links() -> io::Result<()> {
        let temp = std::env::temp_dir().canonicalize()?.join(format!("door-files-{}", crate::random::uuid()?));
        let root = temp.join("root");
        std::fs::create_dir_all(&root)?;
        let file = temp.join("file");
        let link = temp.join("link");
        std::fs::write(&file, "content")?;
        std::os::unix::fs::symlink(&file, &link)?;
        let read = |f: &Path| read_beneath("/", f.to_string_lossy().trim_start_matches('/'), 100);
        let regular = read(&file);
        let symlink = read(&link);
        let escape = read_beneath(&root.to_string_lossy(), "../file", 100);
        std::fs::remove_dir_all(temp)?;
        assert_eq!(regular.exit, Some(0));
        assert_eq!(regular.stdout, "content");
        assert_eq!(symlink.exit, Some(1));
        assert!(symlink.stdout.is_empty());
        assert_eq!(escape.exit, Some(1));
        Ok(())
    }
}
