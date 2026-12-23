use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use super::{Fixture, Home, MANIFEST_FORMAT, builds, dir, installed, spec, write_manifest};

fn write_exec(path: &Path, mode: u32) {
    fs::write(path, "#!/bin/sh\nexit 99\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn legacy_commit(n: u32) -> String {
    format!("{n:040x}")
}

fn legacy_at(home: &Home, commit: &str, built_ms: i64) -> PathBuf {
    let folder = dir(home.builds().join(commit));
    write_exec(&folder.join("factory"), 0o755);
    write_manifest(&folder, commit, MANIFEST_FORMAT, built_ms);
    folder
}

#[test]
fn legacy_builds_prune_without_displacing_mork_builds() {
    let Fixture(ref home) = Fixture::new();
    let running = installed(home, "a", 1000);
    let pinned = installed(home, "b", 1001);
    let newest = installed(home, "c", 999);
    let second = installed(home, "d", 900);
    let expired = installed(home, "f", 100);
    let legacy_newer = legacy_commit(1);
    let legacy_older = legacy_commit(2);
    legacy_at(home, &legacy_newer, 2000);
    legacy_at(home, &legacy_older, 10);
    let incomplete = dir(home.builds().join("2".repeat(40)));
    dir(home.builds().join("src"));
    fs::write(home.pin(), &pinned).unwrap();

    builds::prune(home, &running, None, std::iter::empty());
    for commit in [&running, &pinned, &newest, &second] {
        assert!(home.builds().join(commit).exists(), "kept Mork build disappeared: {commit}");
    }
    assert!(!home.builds().join(expired).exists());
    assert!(!home.builds().join(&legacy_newer).exists());
    assert!(!home.builds().join(&legacy_older).exists());
    assert!(incomplete.exists());
    assert!(home.builds().join("src").exists());
}

#[test]
fn legacy_builds_stay_while_referenced_or_pin_unreadable_and_prune_on_release() {
    let Fixture(ref home) = Fixture::new();
    let link_root = home.root().parent().unwrap().join(format!("mork-upkeep-link-{}", crate::random::uuid().unwrap()));
    symlink(home.root(), &link_root).unwrap();
    struct RemoveLink(PathBuf);
    impl Drop for RemoveLink {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _guard = RemoveLink(link_root.clone());
    let link_home = Home::new(link_root);

    let mork_running = installed(home, "a", 1000);
    let mork_pinned = installed(home, "b", 1001);
    let running = legacy_commit(10);
    let pinned = legacy_commit(11);
    let reload = legacy_commit(12);
    let target = legacy_commit(13);
    let bin_direct = legacy_commit(14);
    let bin_via_link = legacy_commit(15);
    let unused = legacy_commit(17);
    for commit in [&running, &pinned, &reload, &target, &bin_direct, &bin_via_link, &unused] {
        legacy_at(home, commit, 500);
    }

    let mut target_job = spec("busy/target");
    target_job.env.insert("MORK_BUILD_COMMIT".into(), target.clone());
    let mut direct_job = spec("busy/direct");
    direct_job.mork_bin = home.builds().join(&bin_direct).join("factory").display().to_string();
    let mut link_job = spec("busy/link");
    link_job.mork_bin = link_home.builds().join(&bin_via_link).join("factory").display().to_string();
    let jobs = [target_job, direct_job, link_job];

    // A directory at `pin` makes `read_pin` fail deterministically regardless of uid.
    dir(home.pin());
    builds::prune(home, &running, Some(&reload), jobs.iter());
    assert!(home.builds().join(&unused).exists());

    fs::remove_dir(home.pin()).unwrap();
    fs::write(home.pin(), &pinned).unwrap();
    builds::prune(home, &running, Some(&reload), jobs.iter());
    for commit in [&running, &pinned, &reload, &target, &bin_direct, &bin_via_link] {
        assert!(home.builds().join(commit).exists(), "protected legacy build disappeared: {commit}");
    }
    assert!(!home.builds().join(&unused).exists());

    // Prune through a symlinked Home while job specs use the real path.
    let kept_real = legacy_commit(18);
    legacy_at(home, &kept_real, 500);
    let mut real_path_job = spec("busy/real-through-link-home");
    real_path_job.mork_bin = home.builds().join(&kept_real).join("factory").display().to_string();
    builds::prune(&link_home, &running, Some(&reload), jobs.iter().chain(std::iter::once(&real_path_job)));
    for commit in [&running, &pinned, &reload, &target, &bin_direct, &bin_via_link, &kept_real] {
        assert!(home.builds().join(commit).exists(), "symlink-home protected build disappeared: {commit}");
    }

    fs::write(home.pin(), &mork_pinned).unwrap();
    builds::prune(home, &mork_running, None, std::iter::empty());
    for commit in [&running, &pinned, &reload, &target, &bin_direct, &bin_via_link, &kept_real] {
        assert!(!home.builds().join(commit).exists(), "released legacy build stayed: {commit}");
    }
}

#[test]
fn normal_build_selection_ignores_legacy_builds() {
    let Fixture(ref home) = Fixture::new();
    let commit = legacy_commit(20);
    legacy_at(home, &commit, 1000);
    assert!(builds::manifest(home, &commit).is_none());
    assert!(builds::readers_of(home, 0).is_empty());
    assert!(!builds::binary(home, &commit).exists());
}

#[test]
fn legacy_lookalikes_are_preserved() {
    let Fixture(ref home) = Fixture::new();
    let running = installed(home, "a", 1000);
    let outside = dir(home.root().join("outside"));
    let outside_bin = outside.join("factory");
    write_exec(&outside_bin, 0o755);
    let outside_legacy = dir(outside.join("legacy-target"));
    let outside_target_commit = legacy_commit(30);
    write_exec(&outside_legacy.join("factory"), 0o755);
    write_manifest(&outside_legacy, &outside_target_commit, MANIFEST_FORMAT, 500);
    let outside_manifest = outside.join("manifest.json");

    let valid = legacy_commit(31);
    legacy_at(home, &valid, 500);

    let mut kept = Vec::new();
    let dir_link = home.builds().join(&outside_target_commit);
    symlink(&outside_legacy, &dir_link).unwrap();
    kept.push(dir_link);

    let factory_link_c = legacy_commit(32);
    let factory_link = dir(home.builds().join(&factory_link_c));
    symlink(&outside_bin, factory_link.join("factory")).unwrap();
    write_manifest(&factory_link, &factory_link_c, MANIFEST_FORMAT, 500);
    kept.push(factory_link);

    let manifest_link_c = legacy_commit(33);
    write_manifest(&outside, &manifest_link_c, MANIFEST_FORMAT, 500);
    let manifest_link = dir(home.builds().join(&manifest_link_c));
    write_exec(&manifest_link.join("factory"), 0o755);
    symlink(&outside_manifest, manifest_link.join("manifest.json")).unwrap();
    kept.push(manifest_link);

    let non_exec_c = legacy_commit(34);
    let non_exec = dir(home.builds().join(&non_exec_c));
    write_exec(&non_exec.join("factory"), 0o644);
    write_manifest(&non_exec, &non_exec_c, MANIFEST_FORMAT, 500);
    kept.push(non_exec);

    let factory_dir_c = legacy_commit(35);
    let factory_dir = dir(home.builds().join(&factory_dir_c));
    dir(factory_dir.join("factory"));
    write_manifest(&factory_dir, &factory_dir_c, MANIFEST_FORMAT, 500);
    kept.push(factory_dir);

    let no_factory_c = legacy_commit(36);
    let no_factory = dir(home.builds().join(&no_factory_c));
    write_manifest(&no_factory, &no_factory_c, MANIFEST_FORMAT, 500);
    kept.push(no_factory);

    let no_manifest_c = legacy_commit(37);
    let no_manifest = dir(home.builds().join(&no_manifest_c));
    write_exec(&no_manifest.join("factory"), 0o755);
    kept.push(no_manifest);

    for (n, extra) in [(38, "web"), (39, "mork")] {
        let c = legacy_commit(n);
        let d = legacy_at(home, &c, 500);
        dir(d.join(extra));
        kept.push(d);
    }
    let extra_file_c = legacy_commit(40);
    let extra_file = legacy_at(home, &extra_file_c, 500);
    fs::write(extra_file.join("extra"), "x").unwrap();
    kept.push(extra_file);

    let upper_c = "A".repeat(40);
    kept.push(legacy_at(home, &upper_c, 500));
    let short_c = "b".repeat(39);
    kept.push(legacy_at(home, &short_c, 500));

    let bad_json_c = legacy_commit(41);
    let bad_json = dir(home.builds().join(&bad_json_c));
    write_exec(&bad_json.join("factory"), 0o755);
    fs::write(bad_json.join("manifest.json"), "{not json").unwrap();
    kept.push(bad_json);

    let bad_fmt_c = legacy_commit(42);
    let bad_fmt = dir(home.builds().join(&bad_fmt_c));
    write_exec(&bad_fmt.join("factory"), 0o755);
    write_manifest(&bad_fmt, &bad_fmt_c, MANIFEST_FORMAT + 1, 500);
    kept.push(bad_fmt);

    let mismatch_c = legacy_commit(43);
    let mismatch = dir(home.builds().join(&mismatch_c));
    write_exec(&mismatch.join("factory"), 0o755);
    write_manifest(&mismatch, &legacy_commit(44), MANIFEST_FORMAT, 500);
    kept.push(mismatch);

    let manifest_dir_c = legacy_commit(45);
    let manifest_dir = dir(home.builds().join(&manifest_dir_c));
    write_exec(&manifest_dir.join("factory"), 0o755);
    dir(manifest_dir.join("manifest.json"));
    kept.push(manifest_dir);

    let big_c = legacy_commit(46);
    let big = dir(home.builds().join(&big_c));
    write_exec(&big.join("factory"), 0o755);
    let prefix = format!(
        "{{\"format\":{MANIFEST_FORMAT},\"commit\":\"{big_c}\",\"state_oldest\":0,\"state_newest\":0,\"protocol\":0,\"job_formats\":[],\"reply_schemas\":[],\"built_ms\":500}}"
    );
    let padded = format!("{prefix}{}", " ".repeat((1 << 20) + 1 - prefix.len()));
    fs::write(big.join("manifest.json"), padded).unwrap();
    kept.push(big);

    let unreadable_dir = legacy_at(home, &legacy_commit(47), 500);
    fs::set_permissions(&unreadable_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable_manifest_dir = legacy_at(home, &legacy_commit(48), 500);
    let unreadable_manifest = unreadable_manifest_dir.join("manifest.json");
    fs::set_permissions(&unreadable_manifest, fs::Permissions::from_mode(0o000)).unwrap();
    struct RestoreMode(PathBuf, PathBuf);
    impl Drop for RestoreMode {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            let _ = fs::set_permissions(&self.1, fs::Permissions::from_mode(0o644));
        }
    }
    let _restore = RestoreMode(unreadable_dir.clone(), unreadable_manifest);
    kept.push(unreadable_dir);
    kept.push(unreadable_manifest_dir);

    builds::prune(home, &running, None, std::iter::empty());
    assert!(!home.builds().join(&valid).exists());
    for path in &kept {
        assert!(path.symlink_metadata().is_ok(), "lookalike removed: {}", path.display());
    }
    assert!(outside_bin.is_file());
    assert!(outside_legacy.join("factory").is_file());
    assert!(outside_manifest.is_file());
}
