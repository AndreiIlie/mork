//! Standalone trusted image recipes: TOML parsing and strict path/instruction validation.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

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

/// Configured agent CLI payloads, copied in deterministic order at the end of the Dockerfile.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clis {
    pub claude: Option<CliPayload>,
    pub codex: Option<CliPayload>,
    pub agy: Option<CliPayload>,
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
    /// Configured CLIs in deterministic layer order: `claude`, `codex`, `agy`.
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
    let recipe: Recipe = toml::from_str(text).map_err(|e| format!("invalid recipe TOML: {e}"))?;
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
    for line in normalized.lines() {
        let trimmed = line.trim();
        if current.is_empty() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            continue;
        }
        if !current.is_empty() && trimmed.starts_with('#') {
            continue;
        }
        if let Some(prefix) = trimmed.strip_suffix('\\') {
            current.push_str(prefix);
            current.push(' ');
            continue;
        }
        current.push_str(trimmed);
        check_dockerfile_instruction(&current)?;
        current.clear();
    }
    if !current.is_empty() {
        check_dockerfile_instruction(&current)?;
    }
    Ok(())
}

fn check_dockerfile_instruction(instruction: &str) -> Result<(), String> {
    let keyword = instruction.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
    if matches!(keyword.as_str(), "FROM" | "ARG" | "COPY" | "ADD") {
        return Err(format!(
            "`project_dockerfile` must not contain `{keyword}` instructions; use `base_image` and `inputs` instead"
        ));
    }
    Ok(())
}

fn validate_host_path(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(format!("`{field}` must be a non-empty path"));
    }
    Ok(())
}

fn validate_rel_path(path: &str, field: &str) -> Result<(), String> {
    if path.is_empty()
        || path.ends_with('/')
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || !Path::new(path).components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(format!("`{field}` entry `{path}` must be a relative path with normal components only"));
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
    let ordered: Vec<&str> = seen.into_iter().collect();
    for pair in ordered.windows(2) {
        if pair[1].starts_with(&format!("{}/", pair[0])) {
            return Err(format!("`inputs` entry `{}` collides with `{}`", pair[0], pair[1]));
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
    if entries.is_empty() {
        return Err("`clis` must configure at least one of `claude`, `codex` or `agy`".into());
    }
    let work_prefix = format!("/work/{project}");
    let mut dests: BTreeSet<String> = entries.iter().map(|(name, _)| format!("/usr/local/bin/{name}")).collect();
    for (name, payload) in entries {
        validate_host_path(&payload.binary, &format!("clis.{name}.binary"))?;
        for comp in &payload.companions {
            validate_host_path(&comp.source, &format!("clis.{name}.companions.source"))?;
            validate_container_dest(&comp.dest, &work_prefix)?;
            if !dests.insert(comp.dest.clone()) {
                return Err(format!("duplicate CLI destination path `{}`", comp.dest));
            }
        }
    }
    Ok(())
}

fn validate_container_dest(dest: &str, work_prefix: &str) -> Result<(), String> {
    if !dest.starts_with('/')
        || dest == "/"
        || dest.ends_with('/')
        || dest.contains("//")
        || dest.contains('\\')
        || dest.chars().any(char::is_control)
    {
        return Err(format!("companion `dest` `{dest}` must be a normalized absolute container file path"));
    }
    let rel = &dest[1..];
    if !Path::new(rel).components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("companion `dest` `{dest}` must not contain `.` or `..` components"));
    }
    if dest == work_prefix || dest.starts_with(&format!("{work_prefix}/")) {
        return Err(format!("companion `dest` `{dest}` must not target `{work_prefix}`"));
    }
    Ok(())
}
