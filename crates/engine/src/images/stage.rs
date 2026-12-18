//! Private build-context staging: symlink-safe regular-file streaming, mode normalization and cleanup.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::dockerfile;
use super::recipe::{Recipe, resolve_host_path};
use crate::files;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

/// A staged Docker build context in a private `0700` temporary folder removed on drop.
pub struct StagedContext {
    root: PathBuf,
    context_dir: PathBuf,
    iid_file: PathBuf,
    metadata_file: PathBuf,
    dockerfile: String,
    fingerprint: String,
}

impl StagedContext {
    /// Path to the staged build context holding `Dockerfile`, `inputs/` and `clis/`.
    pub fn context_dir(&self) -> &Path {
        &self.context_dir
    }

    /// Path to the sibling `--iidfile` outside the build context, inside the private temp root.
    pub fn iid_file(&self) -> &Path {
        &self.iid_file
    }

    /// Path to the sibling `--metadata-file` outside the build context, inside the private temp root.
    pub fn metadata_file(&self) -> &Path {
        &self.metadata_file
    }

    /// Rendered Dockerfile written into `context_dir()/Dockerfile`.
    pub fn dockerfile(&self) -> &str {
        &self.dockerfile
    }

    /// Content-derived SHA-256 fingerprint of the recipe and staged files, free of host paths.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

impl Drop for StagedContext {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Serialize)]
struct StagedFileDigest {
    path: String,
    mode: u32,
    sha256: String,
}

#[derive(Serialize)]
struct StagedCliDigest {
    cli: String,
    dest: String,
    mode: u32,
    sha256: String,
}

#[derive(Serialize)]
struct FingerprintInput<'a> {
    format: &'static str,
    project: &'a str,
    base_image: &'a str,
    project_dockerfile: String,
    deps_command: &'a str,
    deps_dir: &'a str,
    inputs: Vec<StagedFileDigest>,
    clis: Vec<StagedCliDigest>,
}

/// Stages a validated recipe into a private temporary build context, refusing symlinks and special files.
pub fn stage(recipe: &Recipe, recipe_dir: &Path) -> Result<StagedContext, String> {
    let source_dir = resolve_host_path(recipe_dir, &recipe.source_dir);
    check_source_dir(&source_dir)?;

    let root = create_private_root()?;
    let mut staged = StagedContext {
        context_dir: root.join("context"),
        iid_file: root.join("image.id"),
        metadata_file: root.join("image.json"),
        root,
        dockerfile: String::new(),
        fingerprint: String::new(),
    };

    create_dir_mode(&staged.context_dir, 0o755).map_err(|e| format!("cannot create build context: {e}"))?;
    let inputs = stage_inputs(recipe, &source_dir, &staged.context_dir)?;
    let clis = stage_clis(recipe, recipe_dir, &staged.context_dir)?;

    let dockerfile_text = dockerfile::render(recipe);
    write_context_file(&staged.context_dir.join("Dockerfile"), dockerfile_text.as_bytes(), 0o644)
        .map_err(|e| format!("cannot write Dockerfile: {e}"))?;

    let fp = FingerprintInput {
        format: "mork-image-v1",
        project: &recipe.project,
        base_image: &recipe.base_image,
        project_dockerfile: dockerfile::normalize_dockerfile_block(&recipe.project_dockerfile),
        deps_command: recipe.deps_command.trim(),
        deps_dir: &recipe.deps_dir,
        inputs,
        clis,
    };
    let canonical = serde_json::to_vec(&fp).map_err(|e| format!("cannot hash staged context: {e}"))?;
    staged.dockerfile = dockerfile_text;
    staged.fingerprint = files::sha256_hex(&canonical);
    Ok(staged)
}

fn check_source_dir(source_dir: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(source_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err("source_dir is missing".into()),
        Err(e) => return Err(format!("cannot inspect source_dir: {e}")),
    };
    if meta.file_type().is_symlink() {
        return Err("source_dir is a symlink; pass the resolved directory path instead".into());
    }
    if !meta.is_dir() {
        return Err("source_dir is not a directory".into());
    }
    Ok(())
}

fn create_private_root() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    loop {
        let seq = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("mork-image-{pid}-{seq}"));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot create private staging folder: {e}")),
        }
    }
}

fn create_dir_mode(dir: &Path, mode: u32) -> io::Result<()> {
    DirBuilder::new().mode(mode).create(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(mode))
}

fn ensure_dir_chain(root: &Path, rel: &Path) -> io::Result<()> {
    let mut current = root.to_path_buf();
    for part in rel.components() {
        current.push(part);
        match DirBuilder::new().mode(0o755).create(&current) {
            Ok(()) => fs::set_permissions(&current, Permissions::from_mode(0o755))?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn stage_inputs(recipe: &Recipe, source_dir: &Path, context_dir: &Path) -> Result<Vec<StagedFileDigest>, String> {
    let inputs_root = context_dir.join("inputs");
    create_dir_mode(&inputs_root, 0o755).map_err(|e| format!("cannot create staged inputs folder: {e}"))?;

    let mut sorted = recipe.inputs.clone();
    sorted.sort();

    let mut digests = Vec::with_capacity(sorted.len());
    for rel in sorted {
        let mut src = open_input_regular(source_dir, &rel)?;
        let mode = normalized_file_mode(&src).map_err(|e| format!("cannot read mode of input '{rel}': {e}"))?;
        let rel_path = Path::new(&rel);
        if let Some(parent) = rel_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            ensure_dir_chain(&inputs_root, parent)
                .map_err(|e| format!("cannot create staged folder for input '{rel}': {e}"))?;
        }
        let sha256 = copy_stream_with_hash(&mut src, &inputs_root.join(rel_path), mode)
            .map_err(|e| format!("cannot stage input '{rel}': {e}"))?;
        digests.push(StagedFileDigest { path: rel, mode, sha256 });
    }
    Ok(digests)
}

fn open_input_regular(source_dir: &Path, rel: &str) -> Result<File, String> {
    let file = mork_sys::open_beneath(source_dir, Path::new(rel)).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("input '{rel}' is missing"),
        _ if mork_sys::not_followed(&e) || e.raw_os_error() == Some(libc_exdev()) => {
            format!("input '{rel}' is a symlink or escapes source_dir")
        }
        _ => format!("cannot open input '{rel}': {e}"),
    })?;
    files::require_regular(file).map_err(|_| format!("input '{rel}' is not a regular file"))
}

fn stage_clis(recipe: &Recipe, recipe_dir: &Path, context_dir: &Path) -> Result<Vec<StagedCliDigest>, String> {
    let clis_root = context_dir.join("clis");
    create_dir_mode(&clis_root, 0o755).map_err(|e| format!("cannot create staged clis folder: {e}"))?;

    let mut digests = Vec::new();
    for (name, payload) in recipe.clis.entries() {
        let cli_dir = clis_root.join(name);
        create_dir_mode(&cli_dir, 0o755).map_err(|e| format!("cannot create staged folder for CLI '{name}': {e}"))?;

        let bin_path = resolve_host_path(recipe_dir, &payload.binary);
        let mut bin_src = open_payload_regular(&bin_path, &format!("CLI '{name}' binary"))?;
        let sha256 = copy_stream_with_hash(&mut bin_src, &cli_dir.join("binary"), 0o755)
            .map_err(|e| format!("cannot stage CLI '{name}' binary: {e}"))?;
        digests.push(StagedCliDigest {
            cli: name.to_owned(),
            dest: format!("/usr/local/bin/{name}"),
            mode: 0o755,
            sha256,
        });

        if !payload.companions.is_empty() {
            let comp_dir = cli_dir.join("companions");
            create_dir_mode(&comp_dir, 0o755)
                .map_err(|e| format!("cannot create staged companions folder for CLI '{name}': {e}"))?;
            for (idx, comp) in payload.companions.iter().enumerate() {
                let label = format!("CLI '{name}' companion '{}'", comp.dest);
                let comp_path = resolve_host_path(recipe_dir, &comp.source);
                let mut src = open_payload_regular(&comp_path, &label)?;
                let mode = normalized_file_mode(&src).map_err(|e| format!("cannot read mode of {label}: {e}"))?;
                let sha256 = copy_stream_with_hash(&mut src, &comp_dir.join(idx.to_string()), mode)
                    .map_err(|e| format!("cannot stage {label}: {e}"))?;
                digests.push(StagedCliDigest { cli: name.to_owned(), dest: comp.dest.clone(), mode, sha256 });
            }
        }
    }
    Ok(digests)
}

fn open_payload_regular(path: &Path, label: &str) -> Result<File, String> {
    let file = mork_sys::open_no_follow(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("{label} is missing"),
        _ if mork_sys::not_followed(&e) => format!("{label} is a symlink; pass the resolved file path instead"),
        _ => format!("cannot open {label}: {e}"),
    })?;
    files::require_regular(file).map_err(|_| format!("{label} is not a regular file"))
}

fn normalized_file_mode(file: &File) -> io::Result<u32> {
    let raw = file.metadata()?.mode();
    Ok(if raw & 0o111 != 0 { 0o755 } else { 0o644 })
}

fn copy_stream_with_hash(src: &mut File, dst_path: &Path, mode: u32) -> io::Result<String> {
    let mut dst = OpenOptions::new().write(true).create_new(true).mode(mode).open(dst_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
    }
    dst.set_permissions(Permissions::from_mode(mode))?;
    dst.flush()?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn write_context_file(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).mode(mode).open(path)?;
    f.write_all(bytes)?;
    f.set_permissions(Permissions::from_mode(mode))?;
    f.flush()
}

// Linux EXDEV (18): returned by openat2(RESOLVE_BENEATH) when a path attempts to leave the root.
fn libc_exdev() -> i32 {
    18
}
