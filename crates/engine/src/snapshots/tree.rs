//! A snapshot's `node_modules` tree: what may be published, and its copy into a checkout.

use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

/// A tree's size: every entry below its root, and the bytes of its files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Size {
    pub entries: u64,
    pub bytes: u64,
}

// A link may climb with leading `..` alone: one after a name could pass through another link and leave the tree.
fn link_stays(target: &Path, depth: usize) -> bool {
    let mut left = depth;
    let mut named = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(_) => named = true,
            Component::ParentDir if !named && left > 0 => left -= 1,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

fn check_entry(path: &Path, depth: usize, dirs: &mut Vec<(PathBuf, usize)>) -> Result<u64, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let kind = meta.file_type();
    if kind.is_dir() {
        dirs.push((path.to_owned(), depth + 1));
    } else if kind.is_symlink() {
        let target = fs::read_link(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !link_stays(&target, depth) {
            return Err(format!("{} links outside node_modules", path.display()));
        }
    } else if kind.is_fifo() || kind.is_socket() || kind.is_block_device() || kind.is_char_device() {
        return Err(format!("{} is no file, folder or link", path.display()));
    } else if meta.permissions().mode() & 0o7000 != 0 {
        return Err(format!("{} has a set-id or sticky bit", path.display()));
    } else {
        return Ok(meta.len());
    }
    Ok(0)
}

/// The size of the tree at `root` when it may be published: a real folder of files, folders and links that stay
/// inside it.
pub fn check(root: &Path) -> Result<Size, String> {
    let meta = fs::symlink_metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
    if !meta.file_type().is_dir() {
        return Err(format!("{} is no folder", root.display()));
    }
    let mut dirs = vec![(root.to_owned(), 0)];
    let mut size = Size::default();
    while let Some((dir, depth)) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            size.bytes += check_entry(&entry.path(), depth, &mut dirs)?;
            size.entries += 1;
        }
    }
    Ok(size)
}

// Owner read/write/search on real directories alone so `remove_dir_all` can clear read-only trees like `0o555`.
fn unseal_dirs(root: &Path) -> io::Result<()> {
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.file_type().is_dir() {
            continue;
        }
        let mode = meta.permissions().mode();
        if mode & 0o700 != 0o700 {
            fs::set_permissions(&dir, fs::Permissions::from_mode(mode | 0o700))?;
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(())
}

/// Removes whatever is at `path`, a link itself and never what it points at, including read-only folders.
pub fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(meta) if meta.file_type().is_dir() => match fs::remove_dir_all(path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                unseal_dirs(path)?;
                fs::remove_dir_all(path)
            }
            result => result,
        },
        Ok(_) => fs::remove_file(path),
    }
}

/// Copies the tree at `src` to the new folder `dst`: new files with their modes, links as links, none followed.
/// The size is of what it copied.
pub fn copy(src: &Path, dst: &Path) -> io::Result<Size> {
    let mut dirs = vec![(src.to_owned(), dst.to_owned())];
    let mut modes = Vec::new();
    let mut size = Size::default();
    while let Some((from, to)) = dirs.pop() {
        fs::create_dir(&to)?;
        modes.push((to.clone(), fs::symlink_metadata(&from)?.permissions()));
        for entry in fs::read_dir(&from)? {
            let entry = entry?;
            let (source, target) = (entry.path(), to.join(entry.file_name()));
            let kind = entry.file_type()?;
            size.entries += 1;
            if kind.is_dir() {
                dirs.push((source, target));
            } else if kind.is_symlink() {
                std::os::unix::fs::symlink(fs::read_link(&source)?, &target)?;
            } else if kind.is_file() {
                size.bytes += fs::copy(&source, &target)?;
            } else {
                return Err(io::Error::other(format!("{} is no file, folder or link", source.display())));
            }
        }
    }
    // A folder's own mode goes on last, so a read-only one still takes its children.
    for (dir, mode) in modes.into_iter().rev() {
        fs::set_permissions(dir, mode)?;
    }
    Ok(size)
}
