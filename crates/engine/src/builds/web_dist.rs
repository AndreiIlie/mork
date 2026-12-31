// A build's `io/web-dist` is made inside its container: read through descriptors, it is copied following no link (M1.1).

use std::fs::File;
use std::path::{Path, PathBuf};

use super::{BuildError, io};

const DIST: &str = "web-dist";

/// Copies the build's `io/web-dist` to `dest`, refusing a link or any entry neither a file nor a folder, and
/// a copy with no `index.html`.
pub(super) fn copy(io_dir: &Path, dest: &Path) -> Result<(), BuildError> {
    let top = mork_sys::open_beneath(io_dir, Path::new(DIST)).map_err(io(format!("no {DIST} the build made")))?;
    if !top.metadata().is_ok_and(|m| m.is_dir()) {
        return Err(BuildError::Bad(format!("the build's {DIST} isn't a folder")));
    }
    let mut todo = vec![(top, PathBuf::new())];
    while let Some((dir, rel)) = todo.pop() {
        let to = dest.join(&rel);
        std::fs::create_dir_all(&to).map_err(io(to.display().to_string()))?;
        let unreadable = || io(format!("{DIST}/{} can't be read", rel.display()));
        for entry in mork_sys::read_dir_of(&dir).map_err(unreadable())? {
            let entry = entry.map_err(unreadable())?;
            let (name, kind) = (entry.file_name(), entry.file_type().map_err(unreadable())?);
            let here = rel.join(&name);
            if kind.is_dir() {
                let sub = mork_sys::open_dir_beneath(&dir, Path::new(&name)).map_err(unreadable())?;
                todo.push((sub, here));
            } else if kind.is_file() {
                copy_file(&dir, Path::new(&name), &here, &dest.join(&here))?;
            } else {
                return Err(BuildError::Bad(format!("{DIST}/{} is neither a file nor a folder", here.display())));
            }
        }
    }
    if !std::fs::symlink_metadata(dest.join("index.html")).is_ok_and(|m| m.is_file()) {
        return Err(BuildError::Bad(format!("the build's {DIST} has no index.html")));
    }
    Ok(())
}

fn copy_file(dir: &File, name: &Path, rel: &Path, to: &Path) -> Result<(), BuildError> {
    let shown = format!("{DIST}/{}", rel.display());
    let mut from = mork_sys::open_file_beneath(dir, name).map_err(io(format!("{shown} can't be read")))?;
    // Read through its descriptor: what was swapped in since the listing is refused as itself.
    if !from.metadata().is_ok_and(|m| m.is_file()) {
        return Err(BuildError::Bad(format!("{shown} isn't a file")));
    }
    let mut out = File::create(to).map_err(io(to.display().to_string()))?;
    std::io::copy(&mut from, &mut out).map_err(io(format!("{shown} can't be copied")))?;
    out.sync_all().map_err(io(to.display().to_string()))
}
