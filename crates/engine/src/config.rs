//! The config file (1.14): `$MORK_CONFIG`, else `~/.config/mork/mork.toml`. Unknown keys,
//! wrong types and missing required keys are errors naming their line, or their key and table.

use std::path::{Path, PathBuf};

use mork_types::config::{CONTEXT_CAP_MAX, CONTEXT_CAP_MIN, Config, PROJECT_REQUIRED, REQUIRED, SEAT_NAMES};

/// What is wrong with the config (1.14), with its line where it has one.
#[derive(Debug)]
pub enum ConfigError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file's text is wrong: `error` says how.
    In {
        path: PathBuf,
        error: Box<ConfigError>,
    },
    /// TOML's own error (syntax, an unknown key, a wrong type).
    Toml {
        line: Option<usize>,
        message: String,
    },
    /// A scalar where a table belongs.
    NotATable {
        line: usize,
        name: String,
        found: &'static str,
    },
    Missing {
        key: String,
        table: String,
    },
    MissingSection {
        table: String,
    },
    UnknownSeat {
        line: usize,
        name: String,
    },
    /// A value TOML reads but 1.14 doesn't allow.
    Value {
        line: usize,
        message: String,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => write!(f, "config {}: {source}", path.display()),
            Self::In { path, error } => write!(f, "config {}: {error}", path.display()),
            Self::Toml { line: Some(line), message } => write!(f, "line {line}: {message}"),
            Self::Toml { line: None, message } => write!(f, "{message}"),
            Self::NotATable { line, name, found } => write!(f, "line {line}: `{name}` must be a table, not {found}"),
            Self::Missing { key, table } => write!(f, "missing key `{key}` in [{table}]"),
            Self::MissingSection { table } => write!(f, "missing section [{table}]"),
            Self::UnknownSeat { line, name } => write!(f, "line {line}: unknown seat `{name}`"),
            Self::Value { line, message } => write!(f, "line {line}: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<ConfigError> for String {
    fn from(e: ConfigError) -> Self {
        e.to_string()
    }
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MORK_CONFIG").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".config/mork/mork.toml"))
}

/// Reads and checks the config.
pub fn read(path: &Path) -> Result<Config, ConfigError> {
    read_text(path).map(|(_, config)| config)
}

pub(crate) fn read_text(path: &Path) -> Result<(String, Config), ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read { path: path.to_owned(), source })?;
    let cfg = parse(&text).map_err(|e| ConfigError::In { path: path.to_owned(), error: Box::new(e) })?;
    Ok((text, cfg))
}

pub(crate) fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset).map_or(1, |s| s.matches('\n').count() + 1)
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| located(text, &e))?;
    tables_are_tables(text, &table)?;
    for (name, keys) in REQUIRED {
        let t = table.get(*name).and_then(|v| v.as_table());
        for key in *keys {
            if !t.is_some_and(|t| t.contains_key(*key)) {
                return Err(ConfigError::Missing { key: (*key).to_owned(), table: (*name).to_owned() });
            }
        }
    }
    if let Some(projects) = table.get("projects").and_then(|v| v.as_table()) {
        for (name, p) in projects {
            for key in PROJECT_REQUIRED {
                if !p.as_table().is_some_and(|t| t.contains_key(*key)) {
                    return Err(ConfigError::Missing { key: (*key).to_owned(), table: format!("projects.{name}") });
                }
            }
            if !p.as_table().is_some_and(|t| t.contains_key("container")) {
                return Err(ConfigError::MissingSection { table: format!("projects.{name}.container") });
            }
        }
    }
    let mut config: Config = toml::from_str(text).map_err(|e| in_project(text, &e))?;
    let table = toml::de::DeTable::parse(text).map_err(|e| located(text, &e))?;
    config.project_order =
        file_order(table.get_ref(), "projects").into_iter().map(mork_types::ProjectId::new).collect();
    config.pool_order = file_order(table.get_ref(), "pools");
    config.seats.remove("planner");
    config.seats.remove("baseline");
    for name in config.seats.keys() {
        if !SEAT_NAMES.contains(&name.as_str()) {
            let line = text.find(&format!("[seats.{name}]")).map_or(1, |o| line_of(text, o));
            return Err(ConfigError::UnknownSeat { line, name: name.clone() });
        }
    }
    if config.mork.max_test_runs < 1 {
        return Err(ConfigError::Value {
            line: line_at(text, "max_test_runs"),
            message: "`max_test_runs` must be a whole number from 1".into(),
        });
    }
    context_settings(text, &config.mork)?;
    slice(text, &config.slice)?;
    crate::config_checks::check(text, &mut config)?;
    Ok(config)
}

fn context_settings(text: &str, settings: &mork_types::config::MorkConfig) -> Result<(), ConfigError> {
    if settings.context_cap != 0 && !(CONTEXT_CAP_MIN..=CONTEXT_CAP_MAX).contains(&settings.context_cap) {
        return Err(ConfigError::Value {
            line: key_line(text, &["mork"], "context_cap"),
            message: format!("`context_cap` must be 0 or between {CONTEXT_CAP_MIN} and {CONTEXT_CAP_MAX}"),
        });
    }
    if settings.fresh_context_percent > 100 {
        return Err(ConfigError::Value {
            line: key_line(text, &["mork"], "fresh_context_percent"),
            message: "`fresh_context_percent` must be a whole percentage from 0 to 100".into(),
        });
    }
    Ok(())
}

// What systemd itself would refuse, refused here with its line: else every job's start fails.
fn slice(text: &str, s: &mork_types::config::SliceConfig) -> Result<(), ConfigError> {
    for (key, w) in [("cpu_weight", s.cpu_weight), ("io_weight", s.io_weight)] {
        if !(1..=10_000).contains(&w) {
            let message = format!("`{key}` must be a whole number from 1 to 10000");
            return Err(ConfigError::Value { line: key_line(text, &["slice"], key), message });
        }
    }
    let m = s.memory_high.as_str();
    let ok = match m.strip_suffix('%') {
        Some(p) => p.parse::<u8>().is_ok_and(|p| (1..=100).contains(&p)),
        None => {
            let digits = m.strip_suffix(['K', 'M', 'G', 'T']).unwrap_or(m);
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        }
    };
    if !ok {
        let message = "`memory_high` must be a share of the RAM (`75%`) or a size (`24G`)".into();
        return Err(ConfigError::Value { line: key_line(text, &["slice"], "memory_high"), message });
    }
    Ok(())
}

// A top-level table's keys in the order the file gives them, which the parsed maps lose.
fn file_order(table: &toml::de::DeTable<'_>, name: &str) -> Vec<String> {
    let entries = table.get(name).and_then(|v| v.get_ref().as_table());
    let mut found: Vec<_> =
        entries.into_iter().flat_map(|t| t.iter()).map(|(k, _)| (k.span().start, k.get_ref().to_string())).collect();
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, n)| n).collect()
}

// The top-level tables, and each project, seat, tunnel, pool and tickets entry, must be tables: a scalar there
// is a wrong type, named with its line, not a missing key (M1.27).
fn tables_are_tables(text: &str, table: &toml::Table) -> Result<(), ConfigError> {
    for name in REQUIRED.iter().map(|r| r.0).chain(["internals", "projects", "seats", "slice", "pools", "tunnels"]) {
        if let Some(v) = table.get(name).filter(|v| !v.is_table()) {
            let line = key_line(text, &[], name);
            return Err(ConfigError::NotATable { line, name: name.to_owned(), found: v.type_str() });
        }
    }
    for outer in ["projects", "seats", "tunnels", "pools"] {
        for (name, v) in table.get(outer).and_then(|v| v.as_table()).into_iter().flatten() {
            if !v.is_table() {
                let line = key_line(text, &[outer], name);
                return Err(ConfigError::NotATable { line, name: format!("{outer}.{name}"), found: v.type_str() });
            }
        }
    }
    for (name, p) in table.get("projects").and_then(|v| v.as_table()).into_iter().flatten() {
        if let Some(v) = p.as_table().and_then(|t| t.get("tickets")).filter(|v| !v.is_table()) {
            let line = key_line(text, &["projects", name], "tickets");
            return Err(ConfigError::NotATable { line, name: format!("projects.{name}.tickets"), found: v.type_str() });
        }
    }
    Ok(())
}

fn clean_header(header: &str) -> String {
    header.split('.').map(|s| s.trim().trim_matches(['"', '\''])).collect::<Vec<_>>().join(".")
}

pub(crate) fn table_line(text: &str, table: &str) -> usize {
    for (i, l) in text.lines().enumerate() {
        let t = l.trim();
        if let Some(h) = t.strip_prefix('[').and_then(|h| h.strip_suffix(']'))
            && clean_header(h.trim_matches(['[', ']']).trim()) == table
        {
            return i + 1;
        }
    }
    1
}

pub(crate) fn key_line(text: &str, path: &[&str], key: &str) -> usize {
    let Ok(root) = toml::de::DeTable::parse(text) else { return 1 };
    let mut table = root.get_ref();
    for part in path {
        let Some(next) = table.get(*part).and_then(|v| v.get_ref().as_table()) else { return 1 };
        table = next;
    }
    table.get_key_value(key).map_or(1, |(key, _)| line_of(text, key.span().start))
}

fn line_at(text: &str, key: &str) -> usize {
    text.lines().position(|l| l.trim_start().starts_with(key)).map_or(1, |i| i + 1)
}

fn located(text: &str, e: &toml::de::Error) -> ConfigError {
    ConfigError::Toml { line: e.span().map(|s| line_of(text, s.start)), message: e.message().trim().to_owned() }
}

// A refused key or value inside a project's tables names that project: TOML's own words don't.
fn in_project(text: &str, e: &toml::de::Error) -> ConfigError {
    let mut error = located(text, e);
    if let ConfigError::Toml { message, .. } = &mut error
        && let Some(name) = e.span().and_then(|s| project_at(text, s.start))
    {
        *message = format!("project `{name}`: {message}");
    }
    error
}

fn project_at(text: &str, at: usize) -> Option<String> {
    let root = toml::de::DeTable::parse(text).ok()?;
    let projects = root.get_ref().get("projects")?.get_ref().as_table()?;
    projects.iter().find(|(_, p)| holds(p.get_ref(), at)).map(|(name, _)| name.get_ref().to_string())
}

fn holds(value: &toml::de::DeValue<'_>, at: usize) -> bool {
    if let Some(items) = value.as_array() {
        return items.iter().any(|v| v.span().contains(&at) || holds(v.get_ref(), at));
    }
    let entries = value.as_table().into_iter().flat_map(|t| t.iter());
    entries.into_iter().any(|(k, v)| k.span().contains(&at) || v.span().contains(&at) || holds(v.get_ref(), at))
}
