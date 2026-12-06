use std::io;
use std::path::{Path, PathBuf};

/// Links `~/.local/bin/mork` to `bin`, refusing to replace anything but a Mork build link.
pub fn link_path(user_home: &Path, bin: &Path) -> io::Result<PathBuf> {
    let link = destination(user_home)?;
    crate::files::link_whole(&link, bin)?;
    Ok(link)
}

/// Keeps the selected build's shortcut, creating it from `bin` if missing or dangling.
pub fn ensure_shortcut(user_home: &Path, bin: &Path) -> io::Result<PathBuf> {
    let link = destination(user_home)?;
    match std::fs::metadata(&link) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(io::Error::other(format!("{} does not point to a file", link.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => crate::files::link_whole(&link, bin)?,
        Err(e) => return Err(e),
    }
    Ok(link)
}

pub(super) fn installed() -> io::Result<PathBuf> {
    destination(&user_home()?)
}

/// Whether a pin or reload may replace the shortcut, checked before a reload execs its target.
pub fn check_shortcut() -> io::Result<()> {
    replaceable(&user_home()?).map(drop)
}

fn user_home() -> io::Result<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from).ok_or_else(|| io::Error::other("no HOME"))
}

fn destination(user_home: &Path) -> io::Result<PathBuf> {
    let link = replaceable(user_home)?;
    std::fs::create_dir_all(user_home.join(".local/bin"))?;
    Ok(link)
}

fn replaceable(user_home: &Path) -> io::Result<PathBuf> {
    let link = user_home.join(".local/bin/mork");
    match std::fs::symlink_metadata(&link) {
        Ok(meta) => {
            let target = std::fs::read_link(&link).ok();
            let a_build = meta.file_type().is_symlink()
                && target.as_ref().and_then(|t| t.file_name()).is_some_and(|n| n == "mork");
            if !a_build {
                return Err(io::Error::other(format!(
                    "{} is there and isn't a link to a Mork build ({}); move it away first",
                    link.display(),
                    target.map_or_else(|| "a file".to_owned(), |t| format!("a link to {}", t.display()))
                )));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn desktop_shortcut_preserves_selection_and_repairs_a_pruned_target() -> io::Result<()> {
        let home = std::env::temp_dir().join(crate::random::uuid()?);
        let selected = home.join("selected/mork");
        let invoking = home.join("invoking/mork");
        for dir in [home.join("selected"), home.join("invoking")] {
            fs::create_dir_all(dir)?;
        }
        fs::write(&selected, "selected")?;
        fs::write(&invoking, "invoking")?;

        let link = home.join(".local/bin/mork");
        assert_eq!(ensure_shortcut(&home, &selected)?, link);
        assert_eq!(fs::read_link(&link)?, selected);
        assert_eq!(ensure_shortcut(&home, &invoking)?, link);
        assert_eq!(fs::read_link(&link)?, selected);

        fs::remove_file(selected)?;
        assert_eq!(ensure_shortcut(&home, &invoking)?, link);
        assert_eq!(fs::read_link(&link)?, invoking);

        fs::remove_file(&link)?;
        fs::write(&link, "unrelated")?;
        assert!(ensure_shortcut(&home, &invoking).is_err());
        assert!(!fs::symlink_metadata(&link)?.is_symlink());
        assert_eq!(fs::read_to_string(&link)?, "unrelated");
        fs::remove_dir_all(home)
    }
}
