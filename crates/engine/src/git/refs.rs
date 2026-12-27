use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

fn invalid() -> io::Error {
    io::Error::other("invalid Git reference")
}

fn sha(value: &str) -> io::Result<mork_types::Sha> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(mork_types::Sha::new(value))
    } else {
        Err(invalid())
    }
}

fn line(input: &mut impl BufRead, buf: &mut String) -> io::Result<usize> {
    buf.clear();
    let n = input.take(8192).read_line(buf)?;
    if n == 8192 { Err(invalid()) } else { Ok(n) }
}

fn read_line_path(path: &Path) -> io::Result<String> {
    let mut buf = String::new();
    line(&mut BufReader::new(File::open(path)?), &mut buf)?;
    Ok(buf.trim_end_matches(['\r', '\n']).to_owned())
}

// Finds the gitdir and commondir for a checkout root, subfolder, linked worktree or submodule.
fn git_dirs(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let dir = std::fs::canonicalize(dir).ok()?;
    if !dir.is_dir() {
        return None;
    }
    for base in dir.ancestors() {
        let dot = base.join(".git");
        let Ok(meta) = std::fs::metadata(&dot) else { continue };
        let git_dir = if meta.is_dir() {
            dot
        } else if meta.is_file() {
            let text = read_line_path(&dot).ok()?;
            let target = text.strip_prefix("gitdir: ")?.trim_start();
            if target.is_empty() {
                return None;
            }
            base.join(target)
        } else {
            continue;
        };
        let common_dir = read_line_path(&git_dir.join("commondir"))
            .ok()
            .filter(|s| !s.is_empty())
            .map_or_else(|| git_dir.clone(), |rel| git_dir.join(rel));
        return Some((git_dir, common_dir));
    }
    None
}

pub(super) fn head_of(dir: &Path) -> Option<String> {
    let (git_dir, common_dir) = git_dirs(dir)?;
    let open = |path: &str| {
        if path == "HEAD" {
            return File::open(git_dir.join(path));
        }
        match File::open(git_dir.join(path)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && common_dir != git_dir => File::open(common_dir.join(path)),
            other => other,
        }
    };
    head(open).ok().map(|h| h.0)
}

pub(super) fn head(open: impl Fn(&str) -> io::Result<File>) -> io::Result<mork_types::Sha> {
    let mut name = "HEAD".to_owned();
    let mut buf = String::new();
    for _ in 0..6 {
        let file = match open(&name) {
            Ok(f) => f,
            Err(e) if name != "HEAD" && e.kind() == io::ErrorKind::NotFound => {
                return packed(open("packed-refs")?, &name);
            }
            Err(e) => return Err(e),
        };
        line(&mut BufReader::new(file), &mut buf)?;
        let value = buf.trim_end();
        let Some(reference) = value.strip_prefix("ref: ") else { return sha(value) };
        if !reference.starts_with("refs/") || reference.split('/').any(|p| p.is_empty() || p.starts_with('.')) {
            return Err(invalid());
        }
        name = reference.to_owned();
    }
    Err(invalid())
}

fn packed(file: File, name: &str) -> io::Result<mork_types::Sha> {
    let mut buf = String::new();
    let mut packed = BufReader::new(file);
    while line(&mut packed, &mut buf)? != 0 {
        if let Some((id, reference)) = buf.trim_end().split_once(' ')
            && reference == name
        {
            return sha(id);
        }
    }
    Err(invalid())
}
