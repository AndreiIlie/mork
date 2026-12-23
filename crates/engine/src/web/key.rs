//! The web bridge's owner-only secret key (fac-671): 32 random bytes stored as 64 ASCII hex digits.

use std::io;
use std::path::Path;

/// Expected character length of the hex-encoded 32-byte key.
pub const KEY_HEX_LEN: usize = 64;

/// Whether `text` is a valid 64-character ASCII hex key.
pub fn is_valid(text: &str) -> bool {
    text.len() == KEY_HEX_LEN && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads and validates an existing key file, failing closed unless it is a regular file (never a link)
/// of this user's, readable by nobody else, holding exactly 64 ASCII hex digits.
pub fn read(path: &Path) -> io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let file = mork_sys::open_no_follow(path)?;
    let meta = file.metadata()?;
    check_metadata(meta.is_file(), meta.uid(), meta.mode(), mork_sys::effective_uid())?;
    let mut raw = String::new();
    file.take((KEY_HEX_LEN + 2) as u64).read_to_string(&mut raw)?;
    if !is_valid(&raw) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("web key must be {KEY_HEX_LEN} ASCII hex digits"),
        ));
    }
    Ok(raw)
}

// The key is the dashboard's whole authority: a file another user owns, or one group or others may
// read or write, is refused.
fn check_metadata(is_file: bool, uid: u32, mode: u32, owner_uid: u32) -> io::Result<()> {
    if !is_file {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "web key isn't a regular file"));
    }
    if uid != owner_uid {
        let why = format!("web key is owned by uid {uid}, not {owner_uid}");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    if mode & 0o077 != 0 {
        let why = format!("web key's mode {:o} lets group or others in; it must be owner-only", mode & 0o777);
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    Ok(())
}

/// Loads `path`, or creates it atomically with mode 0600 when missing; an existing file `read` refuses
/// fails closed and is left as it is.
pub fn load_or_create(path: &Path) -> io::Result<String> {
    match read(path) {
        Ok(key) => Ok(key),
        Err(e) if e.kind() == io::ErrorKind::NotFound => create(path),
        Err(e) => Err(e),
    }
}

fn create(path: &Path) -> io::Result<String> {
    let raw = crate::random::bytes_exact::<32>()?;
    if raw.iter().all(|&b| b == 0) {
        return Err(io::Error::other("random bytes for web key were all zeros"));
    }
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    crate::files::write_whole_mode(path, hex.as_bytes(), 0o600)?;
    Ok(hex)
}

/// Constant-time byte comparison for secret keys.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The dashboard address shared by browser launch and the printed key link.
pub fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

/// The browser URL carrying the key in its fragment.
pub fn link(port: u16, key: &str) -> String {
    format!("{}#key={key}", address(port))
}
