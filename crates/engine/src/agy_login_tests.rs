use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

const OLD: &[u8] = br#"{"token":{"access_token":"fake-access-old","refresh_token":"fake-refresh-old"}}"#;
const NEW: &[u8] = br#"{"access_token":"fake-access-new","refresh_token":"fake-refresh-new"}"#;

struct Rig {
    root: PathBuf,
    home: Home,
}

impl Rig {
    fn new(shared: Option<&[u8]>) -> Self {
        let root = std::env::temp_dir().join(crate::random::uuid().unwrap());
        let home = Home::new(root.join("mork"));
        fs::create_dir_all(home.logins().join("agy")).unwrap();
        fs::create_dir_all(home.login_home()).unwrap();
        let rig = Self { root, home };
        if let Some(bytes) = shared {
            fs::write(rig.shared(), bytes).unwrap();
        }
        rig
    }
    fn shared(&self) -> PathBuf {
        self.home.logins().join(login_files::AGY)
    }
    fn copy(&self) -> PathBuf {
        self.home.login_home().join(cli::agy::TOKEN)
    }
    fn seat(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        fs::create_dir_all(dir.join(STATE)).unwrap();
        dir
    }
    // A trusted run whose agy leaves `wrote` at the token path, by rename or in place.
    fn run(&self, wrote: Option<&[u8]>, rename: bool, succeeded: bool) -> io::Result<bool> {
        let run = Trusted::begin(&self.home)?;
        if let Some(bytes) = wrote {
            if rename {
                let temporary = self.copy().with_extension("tmp");
                fs::write(&temporary, bytes)?;
                fs::rename(temporary, self.copy())?;
            } else {
                fs::write(self.copy(), bytes)?;
            }
        }
        run.finish(succeeded)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn seed_replaces_a_link_a_file_a_fifo_a_socket_and_a_hard_link() {
    let rig = Rig::new(Some(OLD));
    for kind in ["link", "file", "fifo", "socket", "hard"] {
        let dir = rig.seat(kind);
        let token = dir.join(cli::agy::TOKEN);
        let other = dir.join("other");
        match kind {
            "link" => symlink(rig.shared(), &token).unwrap(),
            "file" => fs::write(&token, b"stale").unwrap(),
            "fifo" => assert!(std::process::Command::new("mkfifo").arg(&token).status().unwrap().success()),
            "socket" => {
                // Bound through the folder's descriptor: the whole path can exceed a socket address.
                let state = fs::File::open(dir.join(STATE)).unwrap();
                let short = format!("/proc/self/fd/{}/antigravity-oauth-token", state.as_raw_fd());
                drop(std::os::unix::net::UnixListener::bind(short).unwrap());
            }
            _ => {
                fs::write(&other, b"planted").unwrap();
                fs::hard_link(&other, &token).unwrap();
            }
        }
        assert_eq!(seed(&rig.home, &dir).unwrap().as_deref(), Some(OLD), "{kind}");
        let meta = fs::symlink_metadata(&token).unwrap();
        assert!(meta.is_file() && meta.permissions().mode() & 0o777 == 0o600, "{kind}");
        assert_eq!(fs::read(&token).unwrap(), OLD, "{kind}");
        assert_eq!(fs::read_dir(dir.join(STATE)).unwrap().count(), 1, "{kind}: a temporary file is left");
        if kind == "hard" {
            assert_eq!(fs::read(&other).unwrap(), b"planted");
        }
    }
    assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
}

#[test]
fn seed_refuses_a_folder_a_linked_parent_and_an_unsafe_shared_login() {
    let rig = Rig::new(Some(OLD));
    let folder = rig.seat("folder");
    fs::create_dir(folder.join(cli::agy::TOKEN)).unwrap();
    assert!(seed(&rig.home, &folder).is_err());
    let linked = rig.root.join("linked");
    let elsewhere = rig.seat("elsewhere");
    fs::create_dir_all(&linked).unwrap();
    symlink(elsewhere.join(".gemini"), linked.join(".gemini")).unwrap();
    assert!(seed(&rig.home, &linked).is_err());
    assert_eq!(fs::read_dir(elsewhere.join(STATE)).unwrap().count(), 0);

    let seat = rig.seat("seat");
    let real = rig.root.join("real-token");
    fs::write(&real, OLD).unwrap();
    fs::remove_file(rig.shared()).unwrap();
    symlink(&real, rig.shared()).unwrap();
    let e = seed(&rig.home, &seat).unwrap_err().to_string();
    assert!(e.contains("logins/agy/antigravity-oauth-token") && !e.contains("fake-"), "{e}");
    assert!(!seat.join(cli::agy::TOKEN).exists());
    fs::remove_file(rig.shared()).unwrap();
    fs::create_dir(rig.shared()).unwrap();
    assert!(seed(&rig.home, &seat).is_err());
}

#[test]
fn seed_without_a_shared_login_removes_the_copy() {
    let rig = Rig::new(None);
    let seat = rig.seat("seat");
    fs::write(seat.join(cli::agy::TOKEN), NEW).unwrap();
    assert_eq!(seed(&rig.home, &seat).unwrap(), None);
    assert!(!seat.join(cli::agy::TOKEN).exists() && seat.join(STATE).is_dir());
    assert!(!rig.shared().exists());
}

#[test]
fn one_seats_renewal_never_seeds_another_seat() {
    let rig = Rig::new(Some(OLD));
    let first = rig.seat("first");
    let second = rig.seat("second");
    seed(&rig.home, &first).unwrap();
    fs::write(first.join(cli::agy::TOKEN), NEW).unwrap();
    seed(&rig.home, &second).unwrap();
    assert_eq!(fs::read(first.join(cli::agy::TOKEN)).unwrap(), NEW);
    assert_eq!(fs::read(second.join(cli::agy::TOKEN)).unwrap(), OLD);
    assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
}

#[test]
fn usable_needs_both_tokens_at_one_level() {
    assert!(usable(OLD) && usable(NEW));
    for bad in [
        &b"{}"[..],
        b"",
        b"[]",
        b"\"fake\"",
        br#"{"access_token":"fake-a"}"#,
        br#"{"access_token":"fake-a","refresh_token":""}"#,
        br#"{"access_token":"fake-a","refresh_token":7}"#,
        br#"{"access_token":"fake-a","token":{"refresh_token":"fake-r"}}"#,
        br#"{"auth_method":"oauth","token":{}}"#,
        &NEW[..NEW.len() - 9],
    ] {
        assert!(!usable(bad), "{}", String::from_utf8_lossy(bad));
    }
}

#[test]
fn a_successful_run_publishes_its_refresh_written_either_way() {
    for rename in [false, true] {
        let rig = Rig::new(Some(OLD));
        fs::set_permissions(rig.shared(), fs::Permissions::from_mode(0o640)).unwrap();
        assert!(rig.run(Some(NEW), rename, true).unwrap());
        assert_eq!(fs::read(rig.shared()).unwrap(), NEW);
        assert_eq!(fs::metadata(rig.shared()).unwrap().permissions().mode() & 0o777, 0o640);
        assert!(!rig.copy().exists());
        // The next read starts from the published login and has nothing to publish.
        assert!(rig.run(None, rename, true).unwrap(), "a valid unchanged sign-in is one");
        assert_eq!(fs::read(rig.shared()).unwrap(), NEW);
        rig.run(Some(OLD), rename, true).unwrap();
        assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
        assert_eq!(fs::read_dir(rig.home.logins().join("agy")).unwrap().count(), 2, "token and lock alone");
    }
}

#[test]
fn a_fresh_sign_in_makes_a_private_shared_login() {
    let rig = Rig::new(None);
    rig.run(Some(NEW), true, true).unwrap();
    assert_eq!(fs::read(rig.shared()).unwrap(), NEW);
    assert_eq!(fs::metadata(rig.shared()).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn leftovers_are_discarded_and_never_published() {
    // A replaced token newer than the shared login, as agy 1.6 left it, and a removed login's leftover.
    for shared in [Some(OLD), None] {
        let rig = Rig::new(shared);
        fs::create_dir_all(rig.home.login_home().join(STATE)).unwrap();
        fs::write(rig.copy(), NEW).unwrap();
        assert_eq!(rig.run(None, false, true).unwrap(), shared.is_some());
        assert_eq!(fs::read(rig.shared()).ok().as_deref(), shared);
        assert!(!rig.copy().exists());
    }
    // A link left by an older build is replaced, never written through.
    let rig = Rig::new(Some(OLD));
    fs::create_dir_all(rig.home.login_home().join(STATE)).unwrap();
    symlink(rig.shared(), rig.copy()).unwrap();
    rig.run(Some(b"{}"), false, true).unwrap();
    assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
}

#[test]
fn a_failed_or_unusable_run_leaves_the_shared_login() {
    let rig = Rig::new(Some(OLD));
    assert!(!rig.run(Some(NEW), true, false).unwrap());
    assert_eq!(fs::read(rig.shared()).unwrap(), OLD, "a failed run published");
    assert!(!rig.copy().exists());
    for wrote in [&b"{}"[..], &NEW[..NEW.len() - 9], b"[]", br#"{"access_token":"fake-only"}"#] {
        assert!(!rig.run(Some(wrote), true, true).unwrap(), "an unusable credential counts as a sign-in");
        assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
        assert!(!rig.copy().exists());
    }
}

#[test]
fn a_shared_login_changed_or_removed_during_the_run_wins() {
    let rig = Rig::new(Some(OLD));
    let newer: &[u8] = br#"{"access_token":"fake-access-newer","refresh_token":"fake-refresh-newer"}"#;
    let run = Trusted::begin(&rig.home).unwrap();
    fs::write(rig.copy(), NEW).unwrap();
    fs::write(rig.shared(), newer).unwrap();
    assert!(!run.finish(true).unwrap());
    assert_eq!(fs::read(rig.shared()).unwrap(), newer);

    let run = Trusted::begin(&rig.home).unwrap();
    fs::write(rig.copy(), NEW).unwrap();
    fs::remove_file(rig.shared()).unwrap();
    assert!(!run.finish(true).unwrap());
    assert!(!rig.shared().exists(), "a removed login came back");
    assert!(!rig.copy().exists());
}

#[test]
fn a_non_regular_copy_is_refused_without_its_bytes() {
    let rig = Rig::new(Some(OLD));
    let real = rig.root.join("planted");
    fs::write(&real, NEW).unwrap();
    let run = Trusted::begin(&rig.home).unwrap();
    fs::remove_file(rig.copy()).unwrap();
    symlink(&real, rig.copy()).unwrap();
    let e = run.finish(true).unwrap_err().to_string();
    assert!(!e.contains("fake-"), "{e}");
    assert_eq!(fs::read(rig.shared()).unwrap(), OLD);
    assert!(fs::symlink_metadata(rig.copy()).is_err());
    assert_eq!(fs::read(&real).unwrap(), NEW);
}

#[test]
fn one_trusted_run_holds_the_lock_at_a_time() {
    let rig = Rig::new(Some(OLD));
    let first = Trusted::try_begin(&rig.home).unwrap().unwrap();
    assert!(Trusted::try_begin(&rig.home).unwrap().is_none());
    assert_eq!(fs::read(rig.copy()).unwrap(), OLD, "the refused run touched the holder's copy");
    assert!(first.finish(true).unwrap());
    assert!(!rig.copy().exists());
}

#[test]
fn the_stamp_follows_a_rewrite_and_a_rename() {
    let rig = Rig::new(Some(OLD));
    let seat = rig.seat("seat");
    assert_eq!(stamp(&seat), None);
    seed(&rig.home, &seat).unwrap();
    let first = stamp(&seat).unwrap();
    seed(&rig.home, &seat).unwrap();
    let second = stamp(&seat).unwrap();
    assert_ne!(first, second);
    fs::write(seat.join(cli::agy::TOKEN), NEW).unwrap();
    assert_ne!(stamp(&seat).unwrap(), second);
}
