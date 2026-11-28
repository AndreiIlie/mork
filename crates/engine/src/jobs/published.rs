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
pub(crate) const MAX_TOTAL_BYTES: u64 = 50 << 20;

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

pub(crate) fn read_bounded(file: File, remaining: u64) -> io::Result<Vec<u8>> {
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

fn check_length(size: u64, remaining: u64) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn sized_image(io: &Path, name: &str, bytes: u64) -> io::Result<String> {
        let path = io.join(name);
        File::create_new(&path)?.set_len(bytes)?;
        Ok(path.display().to_string())
    }

    #[test]
    fn reply_counts_unique_copies_across_hand_and_messages() -> io::Result<()> {
        let root = std::env::temp_dir().join(crate::random::uuid()?);
        let io = root.join("io");
        fs::create_dir_all(&io)?;
        fs::create_dir(root.join("job"))?;
        let first = sized_image(&io, "first.png", 20 << 20)?;
        let second = sized_image(&io, "second.png", 20 << 20)?;
        let third = sized_image(&io, "third.png", 10 << 20)?;
        let fourth = sized_image(&io, "one-byte.png", 1)?;
        let mut reply = json!({
            "hand": {"images": [first, second]},
            "messages": [{"images": [first, third, fourth]}]
        });
        assert!(publish(&root, "job", &io, &mut reply).is_empty());
        assert_eq!(reply["hand"]["images"][0], reply["messages"][0]["images"][0]);
        assert_eq!(reply["messages"][0]["images"][1], root.join("job/published/4-third.png").display().to_string());
        assert_eq!(
            reply["messages"][0]["images"][2],
            format!("not published (attachments exceed 50 MiB total): {fourth}")
        );
        assert_eq!(fs::read_dir(root.join("job/published"))?.count(), 0);
        fs::remove_dir_all(root)
    }

    #[test]
    fn image_limit_checks_the_open_file() -> io::Result<()> {
        let root = std::env::temp_dir().join(crate::random::uuid()?);
        fs::create_dir(&root)?;
        let exact = File::open(sized_image(&root, "exact.png", 20 << 20)?)?;
        assert_eq!(read_bounded(exact, MAX_TOTAL_BYTES)?.len(), 20 << 20);
        let over = sized_image(&root, "over.png", (20 << 20) + 1)?;
        assert_eq!(
            read_bounded(File::open(over)?, MAX_TOTAL_BYTES).err().map(|e| e.to_string()),
            Some("image exceeds 20 MiB".into())
        );
        fs::remove_dir_all(root)
    }
}
