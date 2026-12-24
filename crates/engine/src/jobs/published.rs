//! The images a seat's reply attaches (fac-278): each is read beneath its turn's `$MORK_IO` through no symlink and
//! kept as a copy in the job's `published/`, outside every wall, so no path an agent pointed elsewhere is ever read.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The folder of a job's published copies, in its job folder, outside every wall.
pub const FOLDER: &str = "published";
const MAX_IMAGE_BYTES: u64 = 20 << 20;
/// The most one message's or reply's images hold together.
pub const MAX_TOTAL_BYTES: u64 = 50 << 20;

/// Replaces reply images with confined, size-bounded copies and returns their paths. On failure, keeps
/// the refusal reason in the reply and removes the copies it made.
pub fn publish(jobs: &Path, job: &str, io: &Path, reply: &mut Value) -> Vec<String> {
    let mut n = 0usize;
    let mut remaining = MAX_TOTAL_BYTES;
    let mut done: HashMap<String, String> = HashMap::new();
    let mut list = |images: &mut Value| {
        let Value::Array(images) = images else { return true };
        for image in images {
            let Some(src) = image.as_str() else { continue };
            n += 1;
            if let Some(copy) = done.get(src) {
                *image = Value::String(copy.clone());
                continue;
            }
            match copy_of(jobs, job, io, src, n, &mut remaining) {
                Ok(copy) => {
                    done.insert(src.to_owned(), copy.clone());
                    *image = Value::String(copy);
                }
                Err(e) => {
                    *image = Value::String(format!("not published ({e}): {src}"));
                    return false;
                }
            }
        }
        true
    };
    let accepted = reply.pointer_mut("/hand/images").is_none_or(&mut list)
        && reply
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .is_none_or(|messages| messages.iter_mut().filter_map(|m| m.get_mut("images")).all(list));
    if !accepted {
        remove_copies(done.into_values());
        return Vec::new();
    }
    done.into_values().collect()
}

/// Copies `src`, read beneath `io` as a reply's images are, into job `job`'s `published/` as `say-<k>-<name>`, `k` the
/// first number no copy there holds (fac-654): a message keeps the file as it was sent. The copy's path.
pub fn say_copy(jobs: &Path, job: &str, io: &Path, src: &str, remaining: &mut u64) -> io::Result<String> {
    let (name, bytes) = read_in(io, src, remaining)?;
    let dir = folder(jobs, job)?;
    let mut k = 1usize;
    while dir.join(format!("say-{k}-{name}")).symlink_metadata().is_ok() {
        k += 1;
    }
    write_copy(&dir, &format!("say-{k}-{name}"), &bytes)
}

fn copy_of(jobs: &Path, job: &str, io: &Path, src: &str, n: usize, remaining: &mut u64) -> io::Result<String> {
    let (name, bytes) = read_in(io, src, remaining)?;
    write_copy(&folder(jobs, job)?, &format!("{n}-{name}"), &bytes)
}

// The name and bytes of `src`, read through the turn's own `io` only: another folder, a `..`, a link and anything but
// a regular file fail.
fn read_in(io: &Path, src: &str, remaining: &mut u64) -> io::Result<(String, Vec<u8>)> {
    let refused = |why: &str| io::Error::new(io::ErrorKind::InvalidInput, why.to_owned());
    let rel = Path::new(src).strip_prefix(io).map_err(|_| refused("not in your io/ folder, $MORK_IO"))?;
    let name = match rel.file_name().and_then(|f| f.to_str()) {
        Some(name) if rel.components().all(|c| matches!(c, Component::Normal(_))) => name.to_owned(),
        _ => return Err(refused("not a plain path")),
    };
    let bytes = read_bounded(mork_sys::open_beneath(io, rel)?, *remaining)?;
    *remaining -= bytes.len() as u64;
    Ok((name, bytes))
}

/// A regular file's bytes, refused above 20 MiB or `remaining`.
pub fn read_bounded(file: File, remaining: u64) -> io::Result<Vec<u8>> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    check_length(meta.len(), remaining)?;
    let mut bytes = Vec::new();
    // The opened file can grow after the length check.
    file.take(MAX_IMAGE_BYTES.min(remaining) + 1).read_to_end(&mut bytes)?;
    check_length(bytes.len() as u64, remaining)?;
    Ok(bytes)
}

pub(crate) fn check_length(size: u64, remaining: u64) -> io::Result<()> {
    let reason = if size > MAX_IMAGE_BYTES {
        "image exceeds 20 MiB"
    } else if size > remaining {
        "attachments exceed 50 MiB total"
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidData, reason))
}

fn folder(jobs: &Path, job: &str) -> io::Result<PathBuf> {
    mork_sys::mkdir_beneath(&jobs.join(job), Path::new(FOLDER))?;
    Ok(jobs.join(job).join(FOLDER))
}

fn write_copy(dir: &Path, copy: &str, bytes: &[u8]) -> io::Result<String> {
    let path = dir.join(copy);
    if let Err(e) = mork_sys::write_beneath(dir, Path::new(copy), bytes) {
        remove_copies([&path]);
        return Err(e);
    }
    Ok(path.display().to_string())
}

pub(crate) fn remove_copies<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}
