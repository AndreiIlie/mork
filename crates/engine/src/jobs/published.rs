//! The images that messages carry: the limits on those the operator and the orchestrators send, and the copies that
//! finished cards' agents published in their jobs' folders.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path};

use crate::paths::Home;

const MAX_IMAGE_BYTES: u64 = 20 << 20;
/// The most one message's images hold together.
pub const MAX_TOTAL_BYTES: u64 = 50 << 20;

/// The job whose folder holds the image `src`.
pub(crate) fn job_of<'a>(home: &Home, src: &'a str) -> Option<&'a str> {
    match Path::new(src).strip_prefix(home.jobs()).ok()?.components().next()? {
        Component::Normal(job) => job.to_str(),
        _ => None,
    }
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

pub(crate) fn remove_copies<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}
