//! The synchronous PreToolUse decisions passed to Claude on its command line.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

const INVALID: &str = "Cannot verify the Claude tool request.";
const NO_SUBAGENTS: &str =
    "Built-in subagents are not allowed. Delegate with `mork ctl spawn`, and never wait on hidden work.";
const PROTECTED: &str = "The request could access ACCESS.md or files under .ssh.";

type Input = Map<String, Value>;

/// The Agent refusal applies on every Claude seat, including one whose own tools list names Agent.
/// The path restriction belongs to unwalled seats.
pub enum Hook {
    Agent,
    Path,
}

impl Hook {
    /// An error refuses the tool call, including when its input cannot be checked.
    pub fn check(self, reader: impl Read) -> Result<(), &'static str> {
        let event: Value = serde_json::from_reader(reader).map_err(|_| INVALID)?;
        let name = event["tool_name"].as_str().ok_or(INVALID)?;
        let input = event["tool_input"].as_object().ok_or(INVALID)?;
        match self {
            Self::Agent if name == "Agent" => Err(NO_SUBAGENTS),
            Self::Agent => Err(INVALID),
            Self::Path => check_path(name, input, event["cwd"].as_str()),
        }
    }
}

fn optional<'a>(input: &'a Input, key: &str) -> Result<Option<&'a str>, &'static str> {
    input.get(key).map(|v| v.as_str().filter(|s| !s.is_empty()).ok_or(INVALID)).transpose()
}

fn required<'a>(input: &'a Input, key: &str) -> Result<&'a str, &'static str> {
    optional(input, key)?.ok_or(INVALID)
}

fn check_path(name: &str, input: &Input, cwd: Option<&str>) -> Result<(), &'static str> {
    let safe = match name {
        "Bash" => {
            let command = required(input, "command")?;
            !command.contains("ACCESS.md") && !command.contains(".ssh")
        }
        "Read" => checked_path(required(input, "file_path")?, cwd)?.is_file(),
        "Glob" | "Grep" => {
            let pattern = required(input, "pattern")?;
            let root = checked_path(optional(input, "path")?.unwrap_or("."), cwd)?;
            if name == "Glob" { safe_glob(&root, pattern) } else { root.is_file() }
        }
        _ => return Err(INVALID),
    };
    if safe { Ok(()) } else { Err(PROTECTED) }
}

fn protected(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "ACCESS.md") || path.iter().any(|part| part == ".ssh")
}

fn checked_path(value: &str, cwd: Option<&str>) -> Result<PathBuf, &'static str> {
    let path = Path::new(value);
    let path = if path.starts_with("~") {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or(INVALID)?;
        home.join(path.strip_prefix("~").map_err(|_| INVALID)?)
    } else if path.is_relative() {
        let base = cwd.map(Path::new).filter(|p| p.is_absolute()).ok_or(INVALID)?;
        base.join(path)
    } else {
        path.to_owned()
    };
    if protected(&path) {
        return Err(PROTECTED);
    }
    let resolved = path.canonicalize().map_err(|_| PROTECTED)?;
    if protected(&resolved) { Err(PROTECTED) } else { Ok(resolved) }
}

// A fixed directory and a single filename pattern bound the search before traversal. Other scopes are uncertain.
fn safe_glob(root: &Path, pattern: &str) -> bool {
    // Claude passes basename-only globs to a recursive file search.
    let Some((parent, leaf)) = pattern.rsplit_once('/') else { return false };
    let literal = |b: u8| b.is_ascii_alphanumeric() || b"._- ".contains(&b);
    if !parent.split('/').all(|part| !matches!(part, "" | "." | "..") && part.bytes().all(literal)) {
        return false;
    }
    let directory = root.join(parent);
    if protected(&directory) || !directory.canonicalize().is_ok_and(|p| p.is_dir() && !protected(&p)) {
        return false;
    }
    if leaf.is_empty() || !leaf.bytes().all(|b| literal(b) || b == b'*') {
        return false;
    }
    if let Some((prefix, suffix)) = leaf.split_once('*') {
        return !suffix.contains('*')
            && !["ACCESS.md", ".ssh"].iter().any(|name| name.starts_with(prefix) && name.ends_with(suffix));
    }
    let target = directory.join(leaf);
    !matches!(leaf, "." | "..")
        && !protected(&target)
        && target.canonicalize().is_ok_and(|p| p.is_file() && !protected(&p))
}
