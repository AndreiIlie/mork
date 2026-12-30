//! Standalone trusted image recipes: TOML parsing and strict path/instruction validation.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::files;

/// A standalone trusted recipe for building a local Docker agent image.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub project: String,
    pub base_image: String,
    #[serde(default)]
    pub project_dockerfile: String,
    pub source_dir: String,
    pub inputs: Vec<String>,
    pub deps_command: String,
    pub deps_dir: String,
    pub clis: Clis,
}

/// Where a recipe's Vibe is installed in the image, apart from the system's and the project's packages.
pub const VIBE_DIR: &str = "/opt/mork-vibe";

/// The Vibe program that seats run, on the image's `PATH`.
pub const VIBE_PROGRAM: &str = "/usr/local/bin/vibe-app-server";

/// Configured agent CLIs, added in deterministic order at the end of the Dockerfile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clis {
    pub claude: Option<CliPayload>,
    pub codex: Option<CliPayload>,
    pub agy: Option<CliPayload>,
    pub vibe: Option<VibePackage>,
}

/// The `mistral-vibe` release to install in the image; `version` is optional here so that its absence gets named.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VibePackage {
    pub version: Option<String>,
}

/// One agent CLI's standalone executable and optional named companion files.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliPayload {
    pub binary: String,
    #[serde(default)]
    pub companions: Vec<Companion>,
}

/// One companion file copied beside a CLI binary to a fixed container path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Companion {
    pub source: String,
    pub dest: String,
}

impl Clis {
    /// CLIs copied from the host, in deterministic layer order: `claude`, `codex`, `agy`.
    pub fn entries(&self) -> Vec<(&'static str, &CliPayload)> {
        let mut out = Vec::new();
        if let Some(p) = &self.claude {
            out.push(("claude", p));
        }
        if let Some(p) = &self.codex {
            out.push(("codex", p));
        }
        if let Some(p) = &self.agy {
            out.push(("agy", p));
        }
        out
    }

    /// Container installation path for one agent CLI binary.
    pub fn binary_dest(name: &str) -> String {
        format!("/usr/local/bin/{name}")
    }
}

/// Reads and validates a standalone recipe file, returning it with its parent directory.
pub fn load(path: &Path) -> Result<(Recipe, PathBuf), String> {
    let bytes = files::read_regular(path).map_err(|e| format!("cannot read recipe: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "recipe is not valid UTF-8".to_owned())?;
    let recipe = parse(&text)?;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    Ok((recipe, dir))
}

/// Parses and validates a recipe TOML string.
pub fn parse(text: &str) -> Result<Recipe, String> {
    // Never include TOML snippets or serde type-mismatch values, which can contain host paths.
    let recipe: Recipe = toml::from_str(text).map_err(|e| {
        let line = e.span().map(|r| crate::config::line_of(text, r.start));
        match line {
            Some(n) => format!("invalid recipe TOML at line {n}: check syntax, field names and value types"),
            None => "invalid recipe TOML: check syntax, field names and value types".to_owned(),
        }
    })?;
    validate(&recipe)?;
    Ok(recipe)
}

/// Validates every field of a parsed recipe without touching the filesystem.
pub fn validate(recipe: &Recipe) -> Result<(), String> {
    validate_project(&recipe.project)?;
    validate_base_image(&recipe.base_image)?;
    validate_project_dockerfile(&recipe.project_dockerfile)?;
    validate_host_path(&recipe.source_dir, "source_dir")?;
    validate_inputs(&recipe.inputs)?;
    validate_deps_command(&recipe.deps_command)?;
    validate_rel_path(&recipe.deps_dir, "deps_dir")?;
    validate_clis(&recipe.clis, &recipe.project)?;
    Ok(())
}

/// Resolves a recipe host path relative to the recipe file's directory when not absolute.
pub(crate) fn resolve_host_path(recipe_dir: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() { path.to_path_buf() } else { recipe_dir.join(path) }
}

fn validate_project(project: &str) -> Result<(), String> {
    let bytes = project.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err("`project` must be 1 to 64 ASCII characters".into());
    }
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return Err("`project` must start and end with an ASCII letter or digit".into());
    }
    let mut prev_sep = false;
    for &b in bytes {
        let sep = matches!(b, b'.' | b'_' | b'-');
        if !b.is_ascii_alphanumeric() && !sep {
            return Err("`project` may contain only ASCII letters, digits, `.`, `_` and `-`".into());
        }
        if sep && prev_sep {
            return Err("`project` must not contain consecutive separator characters".into());
        }
        prev_sep = sep;
    }
    Ok(())
}

fn validate_base_image(image: &str) -> Result<(), String> {
    if image.is_empty()
        || image.chars().any(|c| c.is_ascii_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'))
    {
        return Err("`base_image` must be a single image reference with no whitespace or quotes".into());
    }
    Ok(())
}

fn validate_project_dockerfile(text: &str) -> Result<(), String> {
    if text.contains('\0') {
        return Err("`project_dockerfile` must not contain NUL bytes".into());
    }
    let normalized = text.replace("\r\n", "\n");
    let mut current = String::new();
    let mut continuing = false;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        let right = line.trim_end();
        if let Some(prefix) = right.strip_suffix('\\') {
            // BuildKit concatenates continued lines directly without inserting a space.
            current.push_str(if current.is_empty() { prefix.trim_start() } else { prefix });
            continuing = true;
            continue;
        }
        current.push_str(if current.is_empty() { trimmed } else { right });
        continuing = false;
        check_dockerfile_instruction(&current)?;
        current.clear();
    }
    if continuing {
        return Err("`project_dockerfile` must not end with a trailing line continuation `\\`".into());
    }
    Ok(())
}

fn check_dockerfile_instruction(instruction: &str) -> Result<(), String> {
    let mut tokens = instruction.split_whitespace();
    let keyword = tokens.next().unwrap_or_default().to_ascii_uppercase();
    if matches!(keyword.as_str(), "FROM" | "ARG" | "COPY" | "ADD") {
        return Err(format!(
            "`project_dockerfile` must not contain `{keyword}` instructions; use `base_image` and `inputs` instead"
        ));
    }
    if keyword == "RUN" {
        for flag in tokens.take_while(|t| t.starts_with("--")) {
            let lower = flag.to_ascii_lowercase();
            if lower == "--mount" || lower.starts_with("--mount=") {
                return Err("`project_dockerfile` must not use `RUN --mount`".into());
            }
        }
    }
    Ok(())
}

fn validate_host_path(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(format!("`{field}` must be a non-empty path"));
    }
    Ok(())
}

/// Whether `rel` is a non-empty `/`-separated path with no control chars, backslashes, `.` or `..`.
pub(crate) fn has_normalized_segments(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && !rel.chars().any(char::is_control)
        && rel.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn validate_rel_path(path: &str, field: &str) -> Result<(), String> {
    if !has_normalized_segments(path) {
        return Err(format!(
            "`{field}` contains an invalid relative path; use normal segments without leading/trailing `/` or `.`/`..`"
        ));
    }
    Ok(())
}

fn validate_inputs(inputs: &[String]) -> Result<(), String> {
    if inputs.is_empty() {
        return Err("`inputs` must list at least one file".into());
    }
    let mut seen = BTreeSet::new();
    for input in inputs {
        validate_rel_path(input, "inputs")?;
        if !seen.insert(input.as_str()) {
            return Err(format!("duplicate `inputs` entry `{input}`"));
        }
    }
    for input in &seen {
        let mut prefix = *input;
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            if seen.contains(parent) {
                return Err(format!("`inputs` entry `{parent}` collides with `{input}`"));
            }
            prefix = parent;
        }
    }
    Ok(())
}

fn validate_deps_command(command: &str) -> Result<(), String> {
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        return Err("`deps_command` must be a non-empty single-line shell command".into());
    }
    Ok(())
}

fn validate_clis(clis: &Clis, project: &str) -> Result<(), String> {
    let entries = clis.entries();
    if entries.is_empty() && clis.vibe.is_none() {
        return Err("`clis` must configure at least one of `claude`, `codex`, `agy` or `vibe`".into());
    }
    if let Some(vibe) = &clis.vibe {
        validate_vibe_version(vibe.version.as_deref())?;
    }
    let work_prefix = format!("/work/{project}");
    let mut dests: BTreeSet<String> = entries.iter().map(|(name, _)| Clis::binary_dest(name)).collect();
    for (name, payload) in entries {
        validate_host_path(&payload.binary, &format!("clis.{name}.binary"))?;
        for comp in &payload.companions {
            validate_host_path(&comp.source, &format!("clis.{name}.companions.source"))?;
            validate_container_dest(&comp.dest, &work_prefix)?;
            if clis.vibe.is_some() && replaces_vibe(&comp.dest) {
                return Err(format!("companion `dest` `{}` is where `clis.vibe` is installed", comp.dest));
            }
            if !dests.insert(comp.dest.clone()) {
                return Err(format!("duplicate CLI destination path `{}`", comp.dest));
            }
        }
    }
    Ok(())
}

fn validate_vibe_version(version: Option<&str>) -> Result<(), String> {
    let number = |part: &str| {
        (1..=9).contains(&part.len())
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    if version.is_some_and(|v| v.split('.').count() == 3 && v.split('.').all(number)) {
        return Ok(());
    }
    Err("`clis.vibe.version` must name one exact mistral-vibe release, as three numbers such as \"3.2.9\"".into())
}

fn replaces_vibe(dest: &str) -> bool {
    [VIBE_DIR, VIBE_PROGRAM].iter().any(|own| Path::new(dest).starts_with(own) || Path::new(own).starts_with(dest))
}

fn validate_container_dest(dest: &str, work_prefix: &str) -> Result<(), String> {
    let Some(rel) = dest.strip_prefix('/') else {
        return Err(format!("companion `dest` `{dest}` must be a normalized absolute container file path"));
    };
    if !has_normalized_segments(rel) {
        return Err(format!("companion `dest` `{dest}` must be a normalized absolute container file path"));
    }
    if dest == work_prefix || dest.starts_with(&format!("{work_prefix}/")) {
        return Err(format!("companion `dest` `{dest}` must not target `{work_prefix}`"));
    }
    Ok(())
}
