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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mork-web-key-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_mode(path: &Path, content: &str, mode: u32) {
        fs::write(path, content).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn key_validation_rejects_bad_inputs() {
        assert!(!is_valid(""));
        assert!(!is_valid(&"a".repeat(63)));
        assert!(!is_valid(&"a".repeat(65)));
        assert!(!is_valid(&format!("{}g", "a".repeat(63))));
        assert!(is_valid(&"a".repeat(64)));
        assert!(is_valid("0123456789abcdefABCDEF0123456789abcdefABCDEF0123456789abcdefABCD"));
    }

    #[test]
    fn load_or_create_makes_mode_0600_key_and_keeps_it() {
        let dir = scratch("create");
        let path = dir.join("web.key");
        let first = load_or_create(&path).unwrap();
        assert!(is_valid(&first));
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let second = load_or_create(&path).unwrap();
        assert_eq!(first, second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_and_load_fail_closed_on_empty_or_malformed_file() {
        let dir = scratch("bad");
        let valid = "0".repeat(64);
        let with_nl = format!("{valid}\n");
        let with_space = format!(" {valid}");
        for (name, content) in [
            ("empty", ""),
            ("short", "abcd"),
            ("nonhex", &"z".repeat(64)),
            ("newline", &with_nl),
            ("space", &with_space),
        ] {
            let path = dir.join(name);
            write_mode(&path, content, 0o600);
            assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert_eq!(load_or_create(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
        }
        let path = dir.join("exact");
        write_mode(&path, &valid, 0o600);
        assert_eq!(read(&path).unwrap(), valid);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_takes_owner_only_modes_and_refuses_loose_ones_untouched() {
        let dir = scratch("modes");
        let valid = "0".repeat(64);
        for mode in [0o400, 0o600] {
            let path = dir.join(format!("{mode:o}"));
            write_mode(&path, &valid, mode);
            assert_eq!(read(&path).unwrap(), valid);
            assert_eq!(load_or_create(&path).unwrap(), valid);
        }
        for mode in [0o640, 0o644, 0o660, 0o601] {
            let path = dir.join(format!("{mode:o}"));
            write_mode(&path, &valid, mode);
            assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(load_or_create(&path).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, mode);
            assert_eq!(fs::read_to_string(&path).unwrap(), valid);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_and_load_refuse_links_and_folders_untouched() {
        let dir = scratch("kinds");
        let target = dir.join("target");
        write_mode(&target, &"0".repeat(64), 0o600);
        let missing = dir.join("missing");
        for (name, to) in [("link", &target), ("dangling", &missing)] {
            let link = dir.join(name);
            std::os::unix::fs::symlink(to, &link).unwrap();
            assert!(read(&link).is_err());
            assert!(load_or_create(&link).is_err());
            assert_eq!(&fs::read_link(&link).unwrap(), to);
        }
        assert_eq!(fs::read_to_string(&target).unwrap(), "0".repeat(64));
        assert!(fs::symlink_metadata(&missing).is_err());
        let folder = dir.join("folder");
        fs::create_dir(&folder).unwrap();
        assert_eq!(read(&folder).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(load_or_create(&folder).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(fs::symlink_metadata(&folder).unwrap().is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_metadata_refuses_another_users_key() {
        assert!(check_metadata(true, 1000, 0o100_600, 1000).is_ok());
        assert_eq!(check_metadata(true, 1001, 0o100_600, 1000).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn constant_time_eq_and_link() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abcdef", b"abcde"));
        assert_eq!(link(41234, "deadbeef"), "http://127.0.0.1:41234/#key=deadbeef");
    }
}
