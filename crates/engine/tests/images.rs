// Offline tests for Docker agent image recipes, Dockerfile rendering and symlink-safe context staging.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use mork_engine::images::{dockerfile, recipe, stage};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        loop {
            let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("mork-img-test-{prefix}-{pid}-{n}"));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create test temp dir: {e}"),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_file(path: &Path, bytes: &[u8], mode: u32) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn fixture_workspace() -> (TempDir, PathBuf) {
    let tmp = TempDir::new("ok");
    let root = tmp.path();
    write_file(&root.join("repo/package.json"), b"{\"name\":\"shop\"}\n", 0o660);
    write_file(&root.join("repo/package-lock.json"), b"{\"lockfileVersion\":3}\n", 0o600);
    write_file(&root.join("repo/scripts/prepare.cjs"), b"#!/usr/bin/env node\n", 0o700);
    write_file(&root.join("repo/src/app.js"), b"console.log('v1');\n", 0o644);
    write_file(&root.join("repo/.env"), b"SECRET=should-never-be-staged\n", 0o600);

    write_file(&root.join("host-clis/claude-bin"), b"claude-v1", 0o600);
    write_file(&root.join("host-clis/codex-native"), b"codex-v1", 0o750);
    write_file(&root.join("host-clis/codex-helper.dat"), b"helper-data", 0o640);
    write_file(&root.join("host-clis/agy-bin"), b"agy-v1", 0o755);

    let recipe_path = root.join("recipe.toml");
    let text = r#"
project = "shop"
base_image = "node:24-bookworm-slim"
project_dockerfile = '''
# install system tools
RUN apt-get update && \
    apt-get install -y --no-install-recommends git ca-certificates && \
    rm -rf /var/lib/apt/lists/*
ENV PLAYWRIGHT_BROWSERS_PATH=/work/shop/node_modules/.browsers
'''
source_dir = "repo"
inputs = ["package.json", "package-lock.json", "scripts/prepare.cjs"]
deps_command = "npm ci --no-audit --no-fund"
deps_dir = "node_modules"

[clis.claude]
binary = "host-clis/claude-bin"

[clis.codex]
binary = "host-clis/codex-native"
companions = [
    { source = "host-clis/codex-helper.dat", dest = "/usr/local/lib/codex/helper.dat" },
]

[clis.agy]
binary = "host-clis/agy-bin"
"#;
    write_file(&recipe_path, text.as_bytes(), 0o644);
    (tmp, recipe_path)
}

#[test]
fn recipe_validation_rejects_unknown_fields_and_invalid_inputs() {
    let base = r#"
project = "shop"
base_image = "node:24-bookworm-slim"
source_dir = "/tmp/repo"
inputs = ["package.json"]
deps_command = "npm ci"
deps_dir = "node_modules"
[clis.claude]
binary = "/tmp/claude"
"#;
    assert!(recipe::parse(base).is_ok());

    let unknown = format!("{base}\nextra = 1\n");
    assert!(recipe::parse(&unknown).is_err());

    for bad_project in ["", "-shop", "shop-", "a..b", "a/b", "my shop", "a__b"] {
        let t = base.replace("\"shop\"", &format!("\"{bad_project}\""));
        assert!(recipe::parse(&t).is_err(), "expected error for project `{bad_project}`");
    }

    for bad_image in ["", "node:24 --platform=linux/amd64", "node:24\"evil"] {
        let t = base.replace("node:24-bookworm-slim", bad_image);
        assert!(recipe::parse(&t).is_err(), "expected error for base_image `{bad_image}`");
    }

    for bad_inputs in [
        "[]",
        "[\"/etc/passwd\"]",
        "[\"../secret\"]",
        "[\"./package.json\"]",
        "[\"scripts/\"]",
        "[\"package.json\", \"package.json\"]",
        "[\"scripts/prepare.cjs\", \"scripts/./prepare.cjs\"]",
        "[\"scripts/prepare.cjs\", \"scripts//prepare.cjs\"]",
        "[\"scripts\", \"scripts/prepare.cjs\"]",
        "[\"scripts\", \"scripts.json\", \"scripts/a\"]",
    ] {
        let t = base.replace("[\"package.json\"]", bad_inputs);
        assert!(recipe::parse(&t).is_err(), "expected error for inputs {bad_inputs}");
    }

    for bad_cmd in ["", "   ", "npm ci\\nRUN id"] {
        let t = base.replace("\"npm ci\"", &format!("\"{bad_cmd}\""));
        assert!(recipe::parse(&t).is_err(), "expected error for deps_command `{bad_cmd}`");
    }

    for bad_deps_dir in ["", "/node_modules", "../node_modules", "node_modules/", "node_modules/.", "a//b"] {
        let t = base.replace("\"node_modules\"", &format!("\"{bad_deps_dir}\""));
        assert!(recipe::parse(&t).is_err(), "expected error for deps_dir `{bad_deps_dir}`");
    }
}

#[test]
fn parse_and_rel_path_errors_never_leak_host_paths() {
    let secret = "/home/operator/private-host-path";
    let malformed = format!("source_dir = \"{secret}\" [unterminated\n");
    let err = recipe::parse(&malformed).unwrap_err();
    assert!(!err.contains(secret), "TOML syntax error leaked host path: {err}");

    let type_mismatch = format!(
        r#"
project = "shop"
base_image = "node:24-bookworm-slim"
source_dir = "{secret}"
inputs = "{secret}/package.json"
deps_command = "npm ci"
deps_dir = "node_modules"
[clis.claude]
binary = "{secret}/claude"
"#
    );
    let err = recipe::parse(&type_mismatch).unwrap_err();
    assert!(!err.contains(secret), "TOML type-mismatch error leaked host path: {err}");

    let abs_input = format!(
        r#"
project = "shop"
base_image = "node:24-bookworm-slim"
source_dir = "{secret}"
inputs = ["{secret}/package.json"]
deps_command = "npm ci"
deps_dir = "node_modules"
[clis.claude]
binary = "{secret}/claude"
"#
    );
    let err = recipe::parse(&abs_input).unwrap_err();
    assert!(!err.contains(secret), "rel-path error leaked host path: {err}");
}

#[test]
fn project_dockerfile_refuses_forbidden_instructions_mounts_and_dangling_continuations() {
    // Use TOML multiline literal strings (''') so backslashes reach validate_project_dockerfile literally.
    let make = |lines: &str| {
        format!(
            "project = \"shop\"\nbase_image = \"node:24-bookworm-slim\"\nproject_dockerfile = '''\n{lines}\n'''\nsource_dir = \"/tmp/repo\"\ninputs = [\"package.json\"]\ndeps_command = \"npm ci\"\ndeps_dir = \"node_modules\"\n[clis.claude]\nbinary = \"/tmp/claude\"\n"
        )
    };

    for forbidden in [
        "FROM alpine:3",
        "  arg FOO=1",
        "COPY clis/claude/binary /tmp/x",
        "ADD https://example.com/a /tmp/a",
        "# ok\nRUN true\ncopy a b",
        "CO\\\nPY clis/agy/binary /tmp/agy",
        "CO\\\n\nPY clis/agy/binary /tmp/agy",
        "FR\\\nOM alpine:3",
        "RUN --mount=type=bind,target=/context ls /context",
        "RUN \\\n\n--mount=type=bind,target=/context ls /context",
        "RUN --mount=target=/context ls /context",
        "RUN echo dangling \\",
        "RUN echo dangling \\\n\n",
    ] {
        assert!(recipe::parse(&make(forbidden)).is_err(), "expected refusal for:\n{forbidden}");
    }

    let allowed = "# COPY in comment is ignored\nRUN echo copy \\\n  add from arg\nENV FOO=bar";
    assert!(recipe::parse(&make(allowed)).is_ok());
}

#[test]
fn clis_validation_rejects_empty_and_bad_or_colliding_companion_dests() {
    let empty_clis = r#"
project = "shop"
base_image = "node:24-bookworm-slim"
source_dir = "/tmp/repo"
inputs = ["package.json"]
deps_command = "npm ci"
deps_dir = "node_modules"
[clis]
"#;
    assert!(recipe::parse(empty_clis).is_err());

    for bad_dest in [
        "relative/path",
        "/",
        "/usr/local/lib/",
        "/usr/local/../bin/x",
        "/usr/local//lib/x",
        "/work/shop",
        "/work/shop/node_modules/x",
        "/work/./shop/evil",
        "/usr/local/bin/./claude",
        "/usr/local/bin/codex",
    ] {
        let t = format!(
            r#"
project = "shop"
base_image = "node:24-bookworm-slim"
source_dir = "/tmp/repo"
inputs = ["package.json"]
deps_command = "npm ci"
deps_dir = "node_modules"
[clis.claude]
binary = "/tmp/claude"
companions = [{{ source = "/tmp/c", dest = "{bad_dest}" }}]
[clis.codex]
binary = "/tmp/codex"
"#
        );
        assert!(recipe::parse(&t).is_err(), "expected error for companion dest `{bad_dest}`");
    }
}

#[test]
fn dockerfile_order_puts_clis_last_without_args_or_host_paths() {
    let (tmp, recipe_path) = fixture_workspace();
    let (rec, _) = recipe::load(&recipe_path).unwrap();
    let rendered = dockerfile::render(&rec);
    let lines: Vec<&str> = rendered.lines().collect();

    assert_eq!(lines[0], "FROM node:24-bookworm-slim");
    assert!(!rendered.contains("ARG "));
    assert!(!rendered.contains("host-clis"));
    assert!(!rendered.contains(&tmp.path().display().to_string()));

    let workdir_idx = lines.iter().position(|l| *l == "WORKDIR /work/shop").unwrap();
    let inputs_idx = lines.iter().position(|l| *l == r#"COPY ["inputs/", "/work/shop/"]"#).unwrap();
    let run_idx = lines
        .iter()
        .position(|l| *l == "RUN ( npm ci --no-audit --no-fund ) && test -d '/work/shop/node_modules'")
        .unwrap();
    let claude_idx =
        lines.iter().position(|l| *l == r#"COPY ["clis/claude/binary", "/usr/local/bin/claude"]"#).unwrap();
    let codex_idx = lines.iter().position(|l| *l == r#"COPY ["clis/codex/binary", "/usr/local/bin/codex"]"#).unwrap();
    let helper_idx = lines
        .iter()
        .position(|l| *l == r#"COPY ["clis/codex/companions/0", "/usr/local/lib/codex/helper.dat"]"#)
        .unwrap();
    let agy_idx = lines.iter().position(|l| *l == r#"COPY ["clis/agy/binary", "/usr/local/bin/agy"]"#).unwrap();

    assert!(0 < workdir_idx);
    assert_eq!(inputs_idx, workdir_idx + 1);
    assert_eq!(run_idx, inputs_idx + 1);
    assert_eq!(claude_idx, run_idx + 1);
    assert_eq!(codex_idx, claude_idx + 1);
    assert_eq!(helper_idx, codex_idx + 1);
    assert_eq!(agy_idx, helper_idx + 1);
    assert_eq!(agy_idx, lines.len() - 1);

    for line in &lines[..claude_idx] {
        assert!(!line.contains("clis/"), "unexpected CLI reference before CLI layers: {line}");
    }
}

#[test]
fn staging_copies_only_declared_files_normalizes_modes_and_cleans_up_on_drop() {
    let (tmp, recipe_path) = fixture_workspace();
    let (rec, dir) = recipe::load(&recipe_path).unwrap();
    let staged = stage::stage(&rec, &dir).unwrap();
    let ctx = staged.context_dir().to_path_buf();
    let root = ctx.parent().unwrap().to_path_buf();

    assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
    assert!(ctx.join("Dockerfile").is_file());
    assert!(ctx.join("inputs/package.json").is_file());
    assert!(ctx.join("inputs/package-lock.json").is_file());
    assert!(ctx.join("inputs/scripts/prepare.cjs").is_file());
    assert!(!ctx.join("inputs/src/app.js").exists());
    assert!(!ctx.join("inputs/.env").exists());

    assert_eq!(fs::metadata(ctx.join("inputs/package.json")).unwrap().mode() & 0o777, 0o644);
    assert_eq!(fs::metadata(ctx.join("inputs/package-lock.json")).unwrap().mode() & 0o777, 0o644);
    assert_eq!(fs::metadata(ctx.join("inputs/scripts/prepare.cjs")).unwrap().mode() & 0o777, 0o755);
    assert_eq!(fs::metadata(ctx.join("clis/claude/binary")).unwrap().mode() & 0o777, 0o755);
    assert_eq!(fs::metadata(ctx.join("clis/codex/binary")).unwrap().mode() & 0o777, 0o755);
    assert_eq!(fs::metadata(ctx.join("clis/codex/companions/0")).unwrap().mode() & 0o777, 0o644);
    assert_eq!(fs::metadata(ctx.join("clis/agy/binary")).unwrap().mode() & 0o777, 0o755);
    assert!(!staged.dockerfile().contains(&tmp.path().display().to_string()));

    drop(staged);
    assert!(!root.exists(), "staging root must be removed on drop");
}

#[test]
fn staging_refuses_symlinks_special_files_and_missing_files_without_leaking_host_paths() {
    let (tmp, recipe_path) = fixture_workspace();
    let host_marker = tmp.path().display().to_string();
    let (rec, dir) = recipe::load(&recipe_path).unwrap();

    fs::remove_file(tmp.path().join("repo/package-lock.json")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("package-lock.json") && err.contains("missing"), "got: {err}");
    assert!(!err.contains(&host_marker), "error leaked host path: {err}");

    symlink(tmp.path().join("repo/package.json"), tmp.path().join("repo/package-lock.json")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("symlink"), "got: {err}");
    assert!(!err.contains(&host_marker), "error leaked host path: {err}");

    fs::remove_file(tmp.path().join("repo/package-lock.json")).unwrap();
    fs::create_dir(tmp.path().join("repo/package-lock.json")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("regular file"), "got: {err}");
    assert!(!err.contains(&host_marker), "error leaked host path: {err}");

    fs::remove_dir(tmp.path().join("repo/package-lock.json")).unwrap();
    let status = Command::new("mkfifo").arg(tmp.path().join("repo/package-lock.json")).status().unwrap();
    assert!(status.success());
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("regular file"), "got: {err}");
    assert!(!err.contains(&host_marker), "error leaked host path: {err}");

    fs::remove_file(tmp.path().join("repo/package-lock.json")).unwrap();
    write_file(&tmp.path().join("repo/package-lock.json"), b"{}\n", 0o644);
    fs::remove_file(tmp.path().join("host-clis/claude-bin")).unwrap();
    symlink(tmp.path().join("host-clis/agy-bin"), tmp.path().join("host-clis/claude-bin")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("symlink") && err.contains("resolved"), "got: {err}");
    assert!(!err.contains(&host_marker), "error leaked host path: {err}");
}

#[test]
fn staging_refuses_symlink_source_dir_trailing_slash_and_symlink_parent() {
    let (tmp, recipe_path) = fixture_workspace();
    let (mut rec, dir) = recipe::load(&recipe_path).unwrap();

    fs::rename(tmp.path().join("repo/scripts"), tmp.path().join("real-scripts")).unwrap();
    symlink(tmp.path().join("real-scripts"), tmp.path().join("repo/scripts")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("symlink"), "got: {err}");

    fs::remove_file(tmp.path().join("repo/scripts")).unwrap();
    fs::rename(tmp.path().join("real-scripts"), tmp.path().join("repo/scripts")).unwrap();
    fs::rename(tmp.path().join("repo"), tmp.path().join("real-repo")).unwrap();
    symlink(tmp.path().join("real-repo"), tmp.path().join("repo")).unwrap();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("source_dir is a symlink"), "got: {err}");

    rec.source_dir = "repo/".into();
    let err = stage::stage(&rec, &dir).err().unwrap();
    assert!(err.contains("source_dir is a symlink"), "trailing slash bypassed symlink refusal: {err}");
}
