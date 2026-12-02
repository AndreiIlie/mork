// A build's `io/web-dist` is made inside its wall: read through descriptors, it is copied following no link (M1.1).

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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::builds::{install, manifest};
    use crate::paths::Home;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    struct Rig {
        base: PathBuf,
        home: Home,
        io: PathBuf,
    }

    // A finished build's `io/` with its binary, manifest and pages, and its extracted source folder.
    fn rig(tag: &str) -> Rig {
        let base = std::env::temp_dir().join(format!("mork-web-dist-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (home, io) = (Home::new(base.join("home")), base.join("io"));
        fs::create_dir_all(home.builds().join("src").join(COMMIT)).unwrap();
        fs::create_dir_all(io.join("web-dist/assets/deep")).unwrap();
        fs::write(io.join("mork"), "binary").unwrap();
        fs::write(io.join("manifest.json"), format!(r#"{{"commit":"{COMMIT}","state_newest":3}}"#)).unwrap();
        fs::write(io.join("web-dist/index.html"), "<h1>app</h1>").unwrap();
        fs::write(io.join("web-dist/assets/app.js"), "js").unwrap();
        fs::write(io.join("web-dist/assets/deep/x.css"), "css").unwrap();
        fs::write(base.join("secret"), "secret").unwrap();
        Rig { base, home, io }
    }

    impl Rig {
        fn refused(&self) {
            assert!(install(&self.home, COMMIT, &self.io, true).is_err());
            assert!(!self.home.builds().join(COMMIT).exists());
            assert!(!self.home.builds().join(format!(".tmp-{COMMIT}")).exists());
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn install_puts_the_pages_in_with_the_binary_and_manifest() {
        let r = rig("fresh");
        install(&r.home, COMMIT, &r.io, true).unwrap();
        let build = r.home.builds().join(COMMIT);
        assert_eq!(fs::read_to_string(build.join("mork")).unwrap(), "binary");
        assert_eq!(manifest(&r.home, COMMIT).unwrap().state_newest, 3);
        for (file, text) in [("index.html", "<h1>app</h1>"), ("assets/app.js", "js"), ("assets/deep/x.css", "css")] {
            assert_eq!(fs::read_to_string(build.join("web/dist").join(file)).unwrap(), text);
        }
        assert!(!r.home.builds().join("src").join(COMMIT).exists());
        assert!(!r.home.builds().join(format!(".tmp-{COMMIT}")).exists());
        let _ = fs::remove_dir_all(&r.base);
    }

    #[test]
    fn install_refuses_links_and_pages_without_an_index() {
        let r = rig("top-link");
        symlink(r.base.join("secret"), r.io.join("web-dist/leak.txt")).unwrap();
        r.refused();

        let r = rig("nested-link");
        symlink(r.base.join("secret"), r.io.join("web-dist/assets/deep/leak.txt")).unwrap();
        r.refused();

        let r = rig("linked-folder");
        symlink(r.base.join("io/web-dist/assets"), r.io.join("web-dist/more")).unwrap();
        r.refused();

        let r = rig("linked-dist");
        fs::rename(r.io.join("web-dist"), r.base.join("dist")).unwrap();
        symlink(r.base.join("dist"), r.io.join("web-dist")).unwrap();
        r.refused();

        let r = rig("no-index");
        fs::remove_file(r.io.join("web-dist/index.html")).unwrap();
        r.refused();
    }
}
