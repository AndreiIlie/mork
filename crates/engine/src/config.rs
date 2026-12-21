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
        }
    }
    let mut config: Config = toml::from_str(text).map_err(|e| located(text, &e))?;
    let table = toml::de::DeTable::parse(text).map_err(|e| located(text, &e))?;
    config.project_order = check_projects(text, table.get_ref())?;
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
    crate::config_checks::caches(text, &mut config.mork)?;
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

fn check_projects(text: &str, table: &toml::de::DeTable<'_>) -> Result<Vec<mork_types::ProjectId>, ConfigError> {
    let projects = table.get("projects").and_then(|v| v.get_ref().as_table());
    for (key, value) in projects.into_iter().flat_map(|p| p.iter()) {
        let name = key.get_ref().as_ref();
        if let Some(project) = value.get_ref().as_table()
            && let Some((waits, _)) = project.get_key_value("orchestrator_waits")
            && project.contains_key("orchestrator_session")
        {
            return Err(ConfigError::Value {
                line: line_of(text, waits.span().start),
                message: format!("project `{name}` must choose either `orchestrator_waits` or `orchestrator_session`"),
            });
        }
    }
    Ok(file_order(table, "projects").into_iter().map(mork_types::ProjectId::new).collect())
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

#[cfg(test)]
mod tests {
    use super::{ConfigError, key_line, parse};

    const WAKE_PROJECT: &str = "[mork]\nproject = \"example.com\"\n[git]\nauthor = \"A <a@b>\"\n\
                               [projects.\"example.com\"]\nrepo = \"/repo\"\nboard = { kind = \"markdown\", path = \"/board\" }\ntest = \"true\"\n";

    #[test]
    fn diagnostic_keys_follow_toml_paths() {
        let text = "projects.example.com.port = 1\n[projects.\"example.com\"] # project\n\"port\" = 2";
        assert_eq!(key_line(text, &["projects", "example.com"], "port"), 3);
        assert_eq!(key_line(text, &["projects", "example", "com"], "port"), 1);
    }

    #[test]
    fn credit_gated_model_exclusions_validate_the_field() -> Result<(), ConfigError> {
        let config = |pool: &str| parse(&format!("[mork]\n[git]\nauthor = 'A <a@b>'\n{pool}"));
        let team = |models: &str| format!("[pools.team]\ncli = 'claude'\nexclude_models = {models}");
        let valid = config(&team("['claude-fable-5-2', 'claude-opus-5-6', 'claude-sonnet-5-6']"))?;
        assert!(valid.claude_pool("team").is_some_and(|p| !p.allows_model("claude-fable-5-2")
            && !p.allows_model("claude-opus-5-6")
            && !p.allows_model("claude-sonnet-5-6")));
        assert!(config(&team("[]"))?.claude_pool("team").is_some_and(|p| p.allows_model("claude-fable-5-2")));
        for (pool, line, problem) in [
            ("[pools.codex]\nexclude_models = []".to_owned(), 5, "built-in pool"),
            (team("['Fable']"), 6, "unknown Claude model ID"),
            (team("['claude-fable-5-2', 'claude-fable-5-2']"), 6, "repeated Claude model ID"),
        ] {
            assert!(matches!(config(&pool), Err(ConfigError::Value { line: l, message })
                if l == line && message.contains("exclude_models") && message.contains(problem)));
        }
        Ok(())
    }

    #[test]
    fn port_range_defaults_only_when_omitted() -> Result<(), ConfigError> {
        let config = |fields: &str| parse(&format!("[mork]\n{fields}\n[git]\nauthor = 'A <a@b>'"));
        assert_eq!(config("")?.mork.port_range, "26000-26999");
        assert_eq!(config("port_range = '41000-41999'")?.mork.port_range, "41000-41999");
        Ok(())
    }

    #[test]
    fn project_passes_validate_modes_thresholds_and_reject_retired_keys() -> Result<(), ConfigError> {
        use mork_types::lookback::{Read, Trigger};

        let config =
            |fields: &str| parse(&format!("{WAKE_PROJECT}\n[projects.\"example.com\".passes.dream]\n{fields}"));
        let auto = config("mode='auto'")?;
        assert_eq!(auto.projects["example.com"].passes[&Read::Dream].mode, Trigger::Auto);
        let scheduled = config("mode='scheduled'\ndays=7")?;
        let pass = &scheduled.projects["example.com"].passes[&Read::Dream];
        assert_eq!((pass.mode, pass.days), (Trigger::Scheduled, Some(7)));
        assert!(matches!(
            config("mode='auto'\nbudget=10"),
            Err(ConfigError::Toml { message, .. }) if message.contains("unknown field") && message.contains("budget")
        ));
        for fields in ["mode='scheduled'", "days=0", "spare=30", "mode='auto'\nedits=8"] {
            assert!(config(fields).is_err(), "{fields}");
        }
        assert!(parse(&format!("{WAKE_PROJECT}\n[projects.\"example.com\".passes.pulse]\nbudget=10")).is_err());
        Ok(())
    }

    #[test]
    fn project_git_author_falls_back_to_global() -> Result<(), ConfigError> {
        let config = parse(&format!(
            "{WAKE_PROJECT}\n[projects.work]\nrepo = '/work'\nboard = {{ kind = 'markdown', path = '/board' }}\n\
             test = 'true'\ngit_author = 'Work Name <work@example.org>'"
        ))?;
        assert_eq!(config.git_author(Some("work")), "Work Name <work@example.org>");
        assert_eq!(config.git_author(Some("example.com")), "A <a@b>");
        assert_eq!(config.git_author(None), "A <a@b>");
        Ok(())
    }

    #[test]
    fn wake_keys_are_mutually_exclusive() {
        for waits in [true, false] {
            let text = format!("{WAKE_PROJECT}orchestrator_waits = {waits}\norchestrator_session = \"session\"\n");
            let Err(ConfigError::Value { line, message }) = parse(&text) else {
                panic!("expected the wake keys to conflict");
            };
            assert_eq!(line, 9);
            assert!(message.contains("example.com"));
            assert!(message.contains("orchestrator_waits"));
            assert!(message.contains("orchestrator_session"));
        }
    }

    #[test]
    fn seat_cache_paths() -> Result<(), ConfigError> {
        let parse_lists = |lists: &str| parse(&WAKE_PROJECT.replace("[git]", &format!("{lists}\n[git]")));
        for entry in ["", ".", "p/./q", "../p", "/p"] {
            assert!(parse_lists(&format!("caches = [{entry:?}]")).is_err());
        }
        assert!(parse_lists("caches=['a']\ncache_files=['a']").is_err());
        let cfg = parse_lists("caches=['a/b','a']\ncache_files=['a/f','b/f']")?;
        assert_eq!(cfg.mork.caches, ["a"]);
        assert_eq!(cfg.mork.cache_files, ["b/f"]);
        Ok(())
    }

    #[test]
    fn a_project_can_enable_waiting_wakes() -> Result<(), ConfigError> {
        let config = parse(&format!("{WAKE_PROJECT}orchestrator_waits = true\n"))?;
        assert!(config.projects.get("example.com").is_some_and(|p| p.orchestrator_waits));
        Ok(())
    }

    #[test]
    fn retired_config_keys_are_refused() {
        let base = "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n";
        for seat in ["assistant", "opus", "astra", "fable", "mocker"] {
            let text = format!("{base}[seats.{seat}]\nweb = false\n");
            assert!(matches!(parse(&text), Err(ConfigError::UnknownSeat { name, .. }) if name == seat));
        }
        let unknown = [
            format!("{base}[seats.foreman]\ncli = \"claude\"\n"),
            format!("{base}[seats.foreman]\nrouting='auto'\n"),
            format!("{base}[seats.foreman.report]\nrouting='shadow'\n"),
            format!("{base}[picks]\npass=[]\n"),
            format!("{base}[seats.foreman.spec]\ncli = \"claude\"\n"),
            format!("{base}[seats.foreman.challenge]\ncli = \"claude\"\n"),
            format!("{base}[survey]\nper_day = 2\n"),
            format!("{WAKE_PROJECT}risk = [\"money\"]\n"),
            format!("{WAKE_PROJECT}window = 2\n"),
        ];
        for text in unknown {
            assert!(matches!(parse(&text), Err(ConfigError::Toml { .. })), "expected refusal for:\n{text}");
        }
    }

    #[test]
    fn context_cap_defaults_validates_bounds_and_allows_zero() -> Result<(), ConfigError> {
        let base = "[mork]\nproject = \"f\"\n";
        let tail = "[git]\nauthor = \"A <a@b>\"\n";
        assert_eq!(parse(&format!("{base}{tail}"))?.mork.context_cap(), Some(200_000));
        assert_eq!(parse(&format!("{base}context_cap = 0\n{tail}"))?.mork.context_cap(), None);
        assert_eq!(parse(&format!("{base}context_cap = 100000\n{tail}"))?.mork.context_cap(), Some(100_000));
        assert_eq!(parse(&format!("{base}context_cap = 1000000\n{tail}"))?.mork.context_cap(), Some(1_000_000));
        for bad in [1, 99_999, 1_000_001] {
            let text = format!("{base}context_cap = {bad}\n{tail}");
            let Err(ConfigError::Value { line, message }) = parse(&text) else {
                panic!("expected context_cap={bad} to fail");
            };
            assert_eq!(line, 3);
            assert!(message.contains("context_cap"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn fresh_context_percent_accepts_whole_percentages_including_zero() -> Result<(), ConfigError> {
        let config = |setting: &str| parse(&format!("[mork]\n{setting}\n[git]\nauthor = \"A <a@b>\"\n"));
        assert_eq!(config("")?.mork.fresh_context_percent, 70);
        for value in [0, 25, 100] {
            assert_eq!(config(&format!("fresh_context_percent = {value}"))?.mork.fresh_context_percent, value);
        }
        for bad in ["-1", "101", "70.5"] {
            assert!(config(&format!("fresh_context_percent = {bad}")).is_err());
        }
        Ok(())
    }

    #[test]
    fn codex_resets_url_defaults_to_the_feed_takes_a_web_url_or_turns_off_empty() -> Result<(), ConfigError> {
        let config = |setting: &str| parse(&format!("[mork]\n{setting}\n[git]\nauthor = \"A <a@b>\"\n"));
        assert_eq!(config("")?.mork.codex_resets_url, "https://codex-resets.com/api/v1/status");
        for value in ["", "http://127.0.0.1:8080/status"] {
            assert_eq!(config(&format!("codex_resets_url = {value:?}"))?.mork.codex_resets_url, value);
        }
        let malformed = ["ftp://example.com/status", "https://", "https://example.com/a b", "example.com"];
        let hostless = ["https://?q=1", "https:///status", "https://:8080/status", "http://#top"];
        for bad in malformed.into_iter().chain(hostless) {
            let Err(ConfigError::Value { line, message }) = config(&format!("codex_resets_url = {bad:?}")) else {
                panic!("expected codex_resets_url={bad} to fail");
            };
            assert_eq!(line, 2);
            assert!(message.contains("codex_resets_url"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn update_check_url_defaults_to_the_endpoint_and_accepts_empty_or_a_request_url() -> Result<(), ConfigError> {
        let config = |setting: &str| parse(&format!("[mork]\n{setting}\n[git]\nauthor = \"A <a@b>\""));
        assert_eq!(config("")?.mork.update_check_url, "https://mork.sh/api/version");
        for value in ["", "http://127.0.0.1:8080/version", "https://example.com/version?channel=stable"] {
            assert_eq!(config(&format!("update_check_url = {value:?}"))?.mork.update_check_url, value);
        }
        for bad in
            ["ftp://example.com/version", "https:///version", "https://example.com/a b", "https://bücher.example/"]
        {
            let Err(ConfigError::Value { line, message }) = config(&format!("update_check_url = {bad:?}")) else {
                panic!("expected update_check_url={bad} to fail");
            };
            assert_eq!(line, 2);
            assert!(message.contains("update_check_url"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn optional_mork_project_and_internals_hide_defaults() -> Result<(), ConfigError> {
        let no_project = "[mork]\n[git]\nauthor = \"A <a@b>\"\n";
        let cfg = parse(no_project)?;
        assert_eq!(cfg.mork.project, None);
        assert!(!cfg.internals.hide);

        let with_hide = "[mork]\n[git]\nauthor = \"A <a@b>\"\n[internals]\nhide = true\n";
        assert!(parse(with_hide)?.internals.hide);

        let scalar_mork = "mork = \"nope\"\n[git]\nauthor = \"A <a@b>\"\n";
        let Err(ConfigError::NotATable { line, name, .. }) = parse(scalar_mork) else {
            panic!("expected scalar mork to fail as NotATable");
        };
        assert_eq!(line, 1);
        assert_eq!(name, "mork");

        let missing_mork = "[git]\nauthor = \"A <a@b>\"\n";
        assert!(matches!(parse(missing_mork), Err(ConfigError::Toml { .. })));
        Ok(())
    }
}
