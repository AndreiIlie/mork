//! Private build-context staging: symlink-safe regular-file streaming, mode normalization and cleanup.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::dockerfile;
use super::recipe::{Recipe, resolve_host_path};
use crate::files;

/// A staged Docker build context in a private `0700` temporary folder removed on drop.
pub struct StagedContext {
    root: PathBuf,
    context_dir: PathBuf,
    iid_file: PathBuf,
    metadata_file: PathBuf,
    dockerfile: String,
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
}

impl Drop for StagedContext {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Stages a validated recipe into a private temporary build context, refusing symlinks and special files.
pub fn stage(recipe: &Recipe, recipe_dir: &Path) -> Result<StagedContext, String> {
    let source_dir = strip_trailing_slashes(&resolve_host_path(recipe_dir, &recipe.source_dir));
    check_source_dir(&source_dir)?;

    let (root, ()) =
        files::temporary(&std::env::temp_dir(), "mork-image", |dir| DirBuilder::new().mode(0o700).create(dir))
            .map_err(|e| format!("cannot create private staging folder: {e}"))?;
    let mut staged = StagedContext {
        context_dir: root.join("context"),
        iid_file: root.join("image.id"),
        metadata_file: root.join("image.json"),
        root,
        dockerfile: String::new(),
    };

    create_dir_mode(&staged.context_dir, 0o755).map_err(|e| format!("cannot create build context: {e}"))?;
    stage_inputs(recipe, &source_dir, &staged.context_dir)?;
    stage_clis(recipe, recipe_dir, &staged.context_dir)?;

    let dockerfile_text = dockerfile::render(recipe);
    write_context_file(&staged.context_dir.join("Dockerfile"), dockerfile_text.as_bytes(), 0o644)
        .map_err(|e| format!("cannot write Dockerfile: {e}"))?;

    staged.dockerfile = dockerfile_text;
    Ok(staged)
}

// A trailing `/` forces Linux `lstat(2)` and `open(O_NOFOLLOW)` to follow a symlink at the final component.
fn strip_trailing_slashes(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[..end]))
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

fn stage_inputs(recipe: &Recipe, source_dir: &Path, context_dir: &Path) -> Result<(), String> {
    let inputs_root = context_dir.join("inputs");
    create_dir_mode(&inputs_root, 0o755).map_err(|e| format!("cannot create staged inputs folder: {e}"))?;

    let mut sorted = recipe.inputs.clone();
    sorted.sort();

    for rel in sorted {
        let mut src = open_input_regular(source_dir, &rel)?;
        let mode = normalized_file_mode(&src).map_err(|e| format!("cannot read mode of input '{rel}': {e}"))?;
        let rel_path = Path::new(&rel);
        if let Some(parent) = rel_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            ensure_dir_chain(&inputs_root, parent)
                .map_err(|e| format!("cannot create staged folder for input '{rel}': {e}"))?;
        }
        copy_stream(&mut src, &inputs_root.join(rel_path), mode)
            .map_err(|e| format!("cannot stage input '{rel}': {e}"))?;
    }
    Ok(())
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

fn stage_clis(recipe: &Recipe, recipe_dir: &Path, context_dir: &Path) -> Result<(), String> {
    let clis_root = context_dir.join("clis");
    create_dir_mode(&clis_root, 0o755).map_err(|e| format!("cannot create staged clis folder: {e}"))?;

    for (name, payload) in recipe.clis.entries() {
        let cli_dir = clis_root.join(name);
        create_dir_mode(&cli_dir, 0o755).map_err(|e| format!("cannot create staged folder for CLI '{name}': {e}"))?;

        let bin_path = strip_trailing_slashes(&resolve_host_path(recipe_dir, &payload.binary));
        let mut bin_src = open_payload_regular(&bin_path, &format!("CLI '{name}' binary"))?;
        copy_stream(&mut bin_src, &cli_dir.join("binary"), 0o755)
            .map_err(|e| format!("cannot stage CLI '{name}' binary: {e}"))?;

        if !payload.companions.is_empty() {
            let comp_dir = cli_dir.join("companions");
            create_dir_mode(&comp_dir, 0o755)
                .map_err(|e| format!("cannot create staged companions folder for CLI '{name}': {e}"))?;
            for (idx, comp) in payload.companions.iter().enumerate() {
                let label = format!("CLI '{name}' companion '{}'", comp.dest);
                let comp_path = strip_trailing_slashes(&resolve_host_path(recipe_dir, &comp.source));
                let mut src = open_payload_regular(&comp_path, &label)?;
                let mode = normalized_file_mode(&src).map_err(|e| format!("cannot read mode of {label}: {e}"))?;
                copy_stream(&mut src, &comp_dir.join(idx.to_string()), mode)
                    .map_err(|e| format!("cannot stage {label}: {e}"))?;
            }
        }
    }
    Ok(())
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

fn copy_stream(src: &mut File, dst_path: &Path, mode: u32) -> io::Result<()> {
    let mut dst = OpenOptions::new().write(true).create_new(true).mode(mode).open(dst_path)?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
    }
    dst.set_permissions(Permissions::from_mode(mode))?;
    dst.flush()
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
