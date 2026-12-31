//! Shared CLI credentials and the files handed to container turns. Host-side operations stay under the opened directory.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{clock, files, paths::Home};

/// A Claude pool's credentials and account files, in its folder [`claude_dir`].
pub const CLAUDE_CREDENTIALS: &str = ".credentials.json";
pub const CLAUDE_CONFIG: &str = ".claude.json";
pub const CODEX: &str = "codex/auth.json";
/// The locks that Codex's own writers of its login take, in this order.
pub(crate) const CODEX_WRITERS: [&str; 2] = ["codex/auth.lock", "codex/auth.json.lock"];
/// Codex's login in the folder that a container's turn is handed.
pub const CODEX_HANDED: &str = "auth.json";
pub const AGY: &str = "agy/antigravity-oauth-token";
/// agy's login in the folder that a container's turn is handed.
pub const AGY_HANDED: &str = "antigravity-oauth-token";
pub const VIBE: &str = "vibe/oidc_tokens.json";
/// Vibe's login in the folder that a container's turn is handed.
pub const VIBE_HANDED: &str = "oidc_tokens.json";

/// A token copy's inode, size and modification time.
pub type Stamp = (u64, u64, i64, i64);

/// The identity of a regular login file beneath `root`: changes on rewrite or atomic rename.
pub fn stamp(root: &Path, rel: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let meta = regular(root, rel).ok()?.metadata().ok()?;
    Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

/// A configured Claude pool's login folder, relative to the logins root.
pub fn claude_dir(name: &str) -> PathBuf {
    Path::new("claude").join(name)
}

/// Opens a regular file beneath the root, through no symlink in the relative path.
pub fn regular(root: &Path, rel: &Path) -> io::Result<File> {
    files::regular_file_beneath(root, rel)
}

pub fn read(root: &Path, rel: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    regular(root, rel)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads a shared login file beneath `logins`, or `None` when absent.
pub fn read_shared(logins: &Path, rel: &str) -> io::Result<Option<Vec<u8>>> {
    match read(logins, Path::new(rel)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("logins/{rel}: {e}"))),
    }
}

/// Descriptor for a CLI whose shared login is copied into private homes and published under a lock.
pub struct PrivateLogin {
    pub label: &'static str,
    pub subdir: &'static str,
    pub shared: &'static str,
    pub lock: &'static str,
    pub local: &'static str,
    pub cleanup: &'static [&'static str],
    /// The folder that holds a trusted run's copy.
    pub dir: fn(&Home) -> PathBuf,
    pub seed: fn(&Home, &Path) -> io::Result<Option<Vec<u8>>>,
    pub usable: fn(&[u8]) -> bool,
}

/// A sign-in, usage read or renewal on a copy of the login, holding the CLI's lock from its seed until the copy is gone.
pub struct Trusted {
    spec: &'static PrivateLogin,
    logins: PathBuf,
    login_home: PathBuf,
    stamp: Option<Stamp>,
    seeded: Option<Vec<u8>>,
    _lock: File,
}

/// What a trusted run left.
pub struct Settled {
    /// Whether the shared login now holds the run's usable copy, published or unchanged.
    pub holds: bool,
    /// The shared login that the run's answer is about; none once another had taken its place.
    pub stamp: Option<Stamp>,
}

impl Trusted {
    /// Waits for the lock, then discards any leftover copy by seeding `login_home`.
    pub fn begin(home: &Home, spec: &'static PrivateLogin) -> io::Result<Self> {
        let lock = private_lock(home, spec)?;
        lock.lock()?;
        Self::seeded(home, spec, lock)
    }

    /// As [`Trusted::begin`], or `None` when another trusted run holds the lock.
    pub fn try_begin(home: &Home, spec: &'static PrivateLogin) -> io::Result<Option<Self>> {
        let lock = private_lock(home, spec)?;
        if !mork_sys::try_lock_exclusive(&lock)? {
            return Ok(None);
        }
        Self::seeded(home, spec, lock).map(Some)
    }

    fn seeded(home: &Home, spec: &'static PrivateLogin, lock: File) -> io::Result<Self> {
        let (logins, login_home) = (home.logins(), (spec.dir)(home));
        // Before the login is read, so a change meanwhile shows.
        let stamp = stamp(&logins, Path::new(spec.shared));
        let mut run = Self { spec, logins, login_home, stamp, seeded: None, _lock: lock };
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&run.login_home)?;
        run.seeded = (spec.seed)(home, &run.login_home)?;
        Ok(run)
    }

    /// The shared login as the run found it.
    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    /// The bytes the run started from.
    pub fn seed(&self) -> Option<&[u8]> {
        self.seeded.as_deref()
    }

    /// Reads the current regular token copy inside `login_home`, or `None` when absent.
    pub fn read_copy(&self) -> io::Result<Option<Vec<u8>>> {
        match read(&self.login_home, Path::new(self.spec.local)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io::Error::new(e.kind(), format!("the {} sign-in's token: {e}", self.spec.label))),
        }
    }

    /// Publishes a usable copy the successful run changed while the shared login still holds what was seeded;
    /// `true` when the shared login now holds the run's usable copy (published or unchanged).
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        Ok(succeeded && self.settle(true)?.holds)
    }

    /// As [`Trusted::finish`], also saying which shared login the run's answer is about. The lock is still held then, so
    /// no later sign-in's is taken for it.
    pub fn settle(self, succeeded: bool) -> io::Result<Settled> {
        if read_shared(&self.logins, self.spec.shared)? != self.seeded {
            return Ok(Settled { holds: false, stamp: None });
        }
        let copy = if succeeded { self.read_copy()?.filter(|c| (self.spec.usable)(c)) } else { None };
        if let Some(copy) = copy.as_ref().filter(|c| self.seeded.as_ref() != Some(*c)) {
            Destination::new(&self.logins, Path::new(self.spec.shared))?.replace(copy)?;
        }
        Ok(Settled { holds: copy.is_some(), stamp: stamp(&self.logins, Path::new(self.spec.shared)) })
    }
}

impl Drop for Trusted {
    // Runs before the lock field is released, so no other trusted run ever seeds over a copy still in use.
    fn drop(&mut self) {
        for rel in self.spec.cleanup {
            let _ = mork_sys::remove_beneath(&self.login_home, Path::new(rel));
        }
    }
}

fn private_lock(home: &Home, spec: &'static PrivateLogin) -> io::Result<File> {
    let logins = home.logins();
    fs::create_dir_all(&logins)?;
    mork_sys::mkdir_beneath(&logins, Path::new(spec.subdir))?;
    lock_file(&logins, Path::new(spec.lock), spec.label)
}

/// Opens a lock file beneath the logins root, without taking the lock.
pub(crate) fn lock_file(logins: &Path, rel: &Path, label: &str) -> io::Result<File> {
    let file = mork_sys::append_beneath(logins, rel)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!("expected a regular {label} lock file")));
    }
    Ok(file)
}

// Held by a Claude pool's sign-in and by Mork's renewal of its login, each to its end. It lies in the logins root, which
// no container mounts: a seat can write in its pool's own folder.
fn claude_lock_file(home: &Home, pool: &str) -> io::Result<File> {
    let logins = home.logins();
    fs::create_dir_all(&logins)?;
    lock_file(&logins, Path::new(&format!("claude.{pool}.lock")), "Claude")
}

/// Takes the Claude pool's login for a sign-in, after waiting for a renewal under way.
pub(crate) fn hold_claude(home: &Home, pool: &str) -> io::Result<File> {
    let file = claude_lock_file(home, pool)?;
    file.lock()?;
    Ok(file)
}

/// Takes the Claude pool's login for a renewal; none while a sign-in to it is under way.
pub fn try_hold_claude(home: &Home, pool: &str) -> io::Result<Option<File>> {
    let file = claude_lock_file(home, pool)?;
    Ok(mork_sys::try_lock_exclusive(&file)?.then_some(file))
}

/// Refuses a Claude pool's folder that could lead a CLI on the host to other files: a seat of an older build could plant a link there.
pub fn claude_unlinked(logins: &Path, pool: &str) -> io::Result<()> {
    let dir = claude_dir(pool);
    for entry in mork_sys::read_dir_of(&mork_sys::open_beneath(logins, &dir)?)? {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            let at = dir.join(entry.file_name());
            return Err(io::Error::other(format!("logins/{} is a link: remove it", at.display())));
        }
    }
    regular(logins, &dir.join(CLAUDE_CREDENTIALS)).map(drop)
}

/// Refuses a shared login file that is no regular one: a seat can plant a link there. None at all is fine.
pub(crate) fn replaceable(logins: &Path, rel: &Path) -> io::Result<()> {
    match regular(logins, rel) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) if mork_sys::not_followed(&e) => {
            Err(io::Error::other(format!("logins/{} is a link, or lies behind one: remove it", rel.display())))
        }
        Err(e) => Err(io::Error::new(e.kind(), format!("logins/{}: {e}", rel.display()))),
        Ok(_) => Ok(()),
    }
}

/// Holds the parent directory open when a seat can change the login path.
pub struct Destination {
    pub(crate) path: PathBuf,
    parent: File,
    name: OsString,
}

impl Destination {
    pub fn new(root: &Path, rel: &Path) -> io::Result<Self> {
        let parent = rel.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let parent = mork_sys::open_beneath(root, parent)?;
        let name = rel.file_name().ok_or_else(|| io::Error::other("missing login file name"))?.into();
        Ok(Self { path: root.join(rel), parent, name })
    }

    fn write_path(&self) -> PathBuf {
        Path::new("/proc/self/fd").join(self.parent.as_raw_fd().to_string()).join(&self.name)
    }

    pub fn replace(&self, bytes: &[u8]) -> io::Result<()> {
        let permissions = match fs::symlink_metadata(self.write_path()) {
            Ok(meta) if meta.is_file() => Some(meta.permissions()),
            Ok(_) => return Err(io::Error::other("expected a regular login file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.stage(bytes, permissions)?.commit()
    }

    pub(crate) fn stage(&self, bytes: &[u8], permissions: Option<Permissions>) -> io::Result<Staged<'_>> {
        let temporary = self.write_path().with_extension(crate::random::uuid()?);
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        let staged = Staged { destination: self, temporary };
        file.write_all(bytes)?;
        if let Some(mode) = permissions {
            file.set_permissions(mode)?;
        }
        file.sync_all()?;
        Ok(staged)
    }
}

pub(crate) struct Staged<'a> {
    destination: &'a Destination,
    temporary: PathBuf,
}

impl Staged<'_> {
    pub(crate) fn commit(self) -> io::Result<()> {
        fs::rename(&self.temporary, self.destination.write_path()).map_err(|e| {
            io::Error::new(e.kind(), format!("could not replace {}: {e}", self.destination.path.display()))
        })
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

/// Publishes the regular file that a sign-in leaves in place of its link.
pub fn publish_codex(home: &Home) -> io::Result<()> {
    let local = home.login_home();
    let rel = Path::new(".codex/auth.json");
    if std::fs::symlink_metadata(local.join(rel))?.is_symlink() {
        return Ok(());
    }
    let logins = home.logins();
    let [writer, commit] = CODEX_WRITERS;
    let _writer = codex_lock(&logins, writer)?;
    let _commit = codex_lock(&logins, commit)?;
    let bytes = read(&local, rel)?;
    Destination::new(&logins, Path::new(CODEX))?.replace(&bytes)?;
    std::fs::remove_file(local.join(rel))?;
    mork_sys::link_beneath(&local, rel, &logins.join(CODEX))
}

// A sign-in catches the signals that would otherwise end this wait.
fn codex_lock(logins: &Path, name: &str) -> io::Result<File> {
    let file = lock_file(logins, Path::new(name), "Codex")?;
    while !mork_sys::try_lock_exclusive(&file)? {
        if mork_sys::term_requested() {
            let why = "ended while another process holds the lock of Codex's login: the shared login is unchanged";
            return Err(io::Error::new(io::ErrorKind::Interrupted, why));
        }
        clock::sleep(Duration::from_millis(20));
    }
    Ok(file)
}
