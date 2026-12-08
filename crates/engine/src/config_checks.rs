// Value checks for config keys added in fac-721, kept beside config.rs to stay under file caps.

use std::collections::{BTreeMap, BTreeSet};

use mork_types::config::{BUILT_IN_POOLS, Cli, Config, PoolConfig, offered};

use crate::config::{ConfigError, key_line, table_line};

pub(crate) fn check(text: &str, config: &mut Config) -> Result<(), ConfigError> {
    check_skills(text, config)?;
    check_pools(text, config)?;
    check_domains(text, &["mork"], &config.mork.domains)?;
    for (name, project) in &config.projects {
        let table = ["projects", name.as_str()];
        check_domains(text, &table, &project.domains)?;
        if project.plat_store.as_deref().is_some_and(|s| !std::path::Path::new(s).is_absolute()) {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "plat_store"),
                message: format!("project {name} plat_store must be an absolute path"),
            });
        }
        if let Some(range) = project.host_ports.iter().find(|r| r.from < 1024) {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "host_ports"),
                message: format!("project `{name}` host_ports includes port {}, below the minimum of 1024", range.from),
            });
        }
    }
    check_projects(text, config)?;
    check_tunnels(text, config)?;
    let feed = &config.mork.codex_resets_url;
    if !feed.is_empty() && !web_url(feed) {
        return Err(ConfigError::Value {
            line: key_line(text, &["mork"], "codex_resets_url"),
            message: "`codex_resets_url` must be empty or an `http://` or `https://` URL with no whitespace".into(),
        });
    }
    let update_url = &config.mork.update_check_url;
    if !update_url.is_empty() && !crate::update_check::request_url(update_url) {
        return Err(ConfigError::Value {
            line: key_line(text, &["mork"], "update_check_url"),
            message: "`update_check_url` must be empty or a valid `http://` or `https://` request URL".into(),
        });
    }
    Ok(())
}

fn has_ws_or_ctrl(s: &str) -> bool {
    s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Whether `s` is a browser link: an `http://` or `https://` URL whose authority names a host, in any script.
pub(crate) fn web_url(s: &str) -> bool {
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
    let authority = rest.map(|r| &r[..r.find(['/', '?', '#']).unwrap_or(r.len())]);
    authority.is_some_and(web_authority) && !has_ws_or_ctrl(s)
}

// Unlike the wall's `destination`, a link's host may be internationalized, and its user info is skipped.
fn web_authority(authority: &str) -> bool {
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if let Some(rest) = hostport.strip_prefix('[') {
        let Some((ip, port)) = rest.split_once(']') else { return false };
        return ip.parse::<std::net::Ipv6Addr>().is_ok() && valid_port(port);
    }
    let (host, port) = hostport.split_at(hostport.find(':').unwrap_or(hostport.len()));
    web_host(host) && valid_port(port)
}

fn valid_port(suffix: &str) -> bool {
    suffix.is_empty()
        || suffix
            .strip_prefix(':')
            .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()) && d.parse::<u16>().is_ok_and(|p| p > 0))
}

fn web_host(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && !label.contains(['[', ']', ':', '@', '\\', '/', '?', '#'])
        })
}

fn check_skills(text: &str, config: &Config) -> Result<(), ConfigError> {
    let Some(skills) = config.mork.skills.as_deref() else { return Ok(()) };
    let ok = skills.starts_with('/') && skills.split('/').all(|c| c != "." && c != "..");
    if !ok {
        return Err(ConfigError::Value {
            line: key_line(text, &["mork"], "skills"),
            message: "`skills` must be an absolute path with no `.` or `..` component".into(),
        });
    }
    Ok(())
}

fn check_pools(text: &str, config: &Config) -> Result<(), ConfigError> {
    let mut labels = BTreeMap::new();
    for (name, pool) in &config.pools {
        if BUILT_IN_POOLS.contains(&name.as_str()) {
            check_built_in_pool(text, name, pool)?;
        } else {
            check_claude_pool(text, config, name, pool, &mut labels)?;
        }
    }
    Ok(())
}

fn check_built_in_pool(text: &str, name: &str, pool: &PoolConfig) -> Result<(), ConfigError> {
    for (field, present) in [
        ("cli", pool.cli.is_some()),
        ("label", pool.label.is_some()),
        ("exclude_models", pool.exclude_models.is_some()),
        ("fable_points_per_dollar", pool.fable_points_per_dollar.is_some()),
    ] {
        if present {
            return Err(ConfigError::Value {
                line: key_line(text, &["pools", name], field),
                message: format!("built-in pool `{name}` does not take `{field}`"),
            });
        }
    }
    check_rate(text, name, "points_per_dollar", pool.points_per_dollar)?;
    check_rate(text, name, "five_hour_points_per_dollar", pool.five_hour_points_per_dollar)
}

fn check_claude_pool<'a>(
    text: &str,
    config: &'a Config,
    name: &'a str,
    pool: &'a PoolConfig,
    labels: &mut BTreeMap<String, &'a str>,
) -> Result<(), ConfigError> {
    let valid_name = !name.is_empty()
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    match pool.cli {
        None => {
            return Err(ConfigError::Value {
                line: key_line(text, &["pools"], name),
                message: format!("unknown pool `{name}`: use a built-in pool or set `cli = \"claude\"`"),
            });
        }
        Some(cli) if cli != Cli::Claude => {
            return Err(ConfigError::Value {
                line: key_line(text, &["pools", name], "cli"),
                message: format!("pool `{name}`: only `cli = \"claude\"` may define named pools"),
            });
        }
        Some(_) => {}
    }
    if !valid_name {
        return Err(ConfigError::Value {
            line: key_line(text, &["pools"], name),
            message: format!("invalid Claude pool name `{name}`: use `[A-Za-z0-9._-]`, not `.` or `..`"),
        });
    }
    check_claude_label(text, config, name, pool, labels)?;
    check_excluded_models(text, name, pool.exclude_models.as_deref().unwrap_or_default())?;
    check_rate(text, name, "points_per_dollar", pool.points_per_dollar)?;
    check_rate(text, name, "fable_points_per_dollar", pool.fable_points_per_dollar)?;
    check_rate(text, name, "five_hour_points_per_dollar", pool.five_hour_points_per_dollar)
}

fn check_excluded_models(text: &str, name: &str, models: &[String]) -> Result<(), ConfigError> {
    let mut seen = BTreeSet::new();
    for model in models {
        let problem = if !offered(Cli::Claude, model) {
            "unknown Claude model ID"
        } else if !seen.insert(model) {
            "repeated Claude model ID"
        } else {
            continue;
        };
        return Err(ConfigError::Value {
            line: key_line(text, &["pools", name], "exclude_models"),
            message: format!("pool `{name}` exclude_models: {problem} `{model}`"),
        });
    }
    Ok(())
}

fn check_claude_label<'a>(
    text: &str,
    config: &'a Config,
    name: &'a str,
    pool: &'a PoolConfig,
    labels: &mut BTreeMap<String, &'a str>,
) -> Result<(), ConfigError> {
    let label_line = || {
        if pool.label.is_some() { key_line(text, &["pools", name], "label") } else { key_line(text, &["pools"], name) }
    };
    if let Some(label) = pool.label.as_deref() {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::Value {
                line: key_line(text, &["pools", name], "label"),
                message: format!("Claude pool `{name}` must have a non-empty label"),
            });
        }
        if BUILT_IN_POOLS.contains(&trimmed) {
            return Err(ConfigError::Value {
                line: key_line(text, &["pools", name], "label"),
                message: format!("Claude pool `{name}` uses the built-in pool label `{trimmed}`"),
            });
        }
    }
    let display = config.pool_label(name);
    let collides = (display != name && config.claude_pool(&display).is_some())
        || display.strip_prefix("claude ").is_some_and(|other| other != name && config.claude_pool(other).is_some());
    if collides {
        return Err(ConfigError::Value {
            line: label_line(),
            message: format!("Claude pool `{name}` label `{display}` collides with another Claude pool name"),
        });
    }
    if let Some(other) = labels.insert(display.clone(), name) {
        return Err(ConfigError::Value {
            line: label_line(),
            message: format!("Claude pools `{other}` and `{name}` share the pool label `{display}`"),
        });
    }
    Ok(())
}

fn check_rate(text: &str, name: &str, key: &str, rate: Option<f64>) -> Result<(), ConfigError> {
    if let Some(value) = rate
        && !(value.is_finite() && value > 0.0)
    {
        return Err(ConfigError::Value {
            line: key_line(text, &["pools", name], key),
            message: format!("pool `{name}` `{key}` must be a finite number greater than 0"),
        });
    }
    Ok(())
}

fn check_passes(text: &str, name: &str, project: &mork_types::config::ProjectConfig) -> Result<(), ConfigError> {
    use mork_types::lookback::Trigger;
    for (read, pass) in &project.passes {
        let thresholds = [pass.landings, pass.edits, pass.notes, pass.days];
        let problem = if pass.mode == Trigger::Auto && thresholds.iter().any(Option::is_some) {
            "auto takes no thresholds"
        } else if thresholds.contains(&Some(0)) {
            "thresholds must be positive"
        } else if pass.mode == Trigger::Scheduled && thresholds.iter().all(Option::is_none) {
            "scheduled requires a threshold"
        } else {
            continue;
        };
        let table = format!("projects.{name}.passes.{}", read.spec().name);
        return Err(ConfigError::Value { line: table_line(text, &table), message: format!("{table}: {problem}") });
    }
    Ok(())
}

fn check_projects(text: &str, config: &mut Config) -> Result<(), ConfigError> {
    for (name, p) in &mut config.projects {
        check_passes(text, name.as_str(), p)?;
        let approval = p.forge.merges_on_approval();
        if let mork_types::config::ForgeConfig::Github { token, approver, .. } = &mut p.forge {
            let table = ["projects", name.as_str(), "forge"];
            if !std::path::Path::new(token).is_absolute() {
                return Err(ConfigError::Value {
                    line: key_line(text, &table, "token"),
                    message: format!("project {name} forge.token must be an absolute path"),
                });
            }
            *approver = approver.as_deref().map(|s| s.trim().to_owned());
            if approval && approver.as_deref().is_none_or(str::is_empty) {
                return Err(ConfigError::Value {
                    line: key_line(text, &table, "merge"),
                    message: format!("project {name} forge.approver is required for approval merges"),
                });
            }
        }
        if p.forge.review_tag().is_some_and(|tag| tag.trim().is_empty()) {
            return Err(ConfigError::Value {
                line: key_line(text, &["projects", name.as_str(), "forge"], "review_tag"),
                message: format!("project `{name}` `review_tag` must not be empty"),
            });
        }
        if let Some(t) = &p.tickets {
            let table = ["projects", name.as_str(), "tickets"];
            if !std::path::Path::new(t.token()).is_absolute() {
                return Err(ConfigError::Value {
                    line: key_line(text, &table, "token"),
                    message: format!("project {name} tickets.token must be an absolute path"),
                });
            }
            let api_ok = t.api().starts_with("https://")
                && t.api().len() > "https://".len()
                && !t.api().ends_with('/')
                && !has_ws_or_ctrl(t.api());
            if !api_ok {
                return Err(ConfigError::Value {
                    line: key_line(text, &table, "api"),
                    message: format!(
                        "project `{name}` `tickets.api` must be an `https://` URL with no trailing `/` or whitespace"
                    ),
                });
            }
            if !web_url(t.page()) {
                return Err(ConfigError::Value {
                    line: key_line(text, &table, "page"),
                    message: format!(
                        "project `{name}` `tickets.page` must be an `http://` or `https://` URL with no whitespace"
                    ),
                });
            }
        }
    }
    Ok(())
}

fn check_tunnels(text: &str, config: &Config) -> Result<(), ConfigError> {
    let mut ports: BTreeMap<u16, &str> = BTreeMap::new();
    for (name, t) in &config.tunnels {
        let table = ["tunnels", name.as_str()];
        if name.is_empty() || has_ws_or_ctrl(name) {
            return Err(ConfigError::Value {
                line: table_line(text, &format!("tunnels.{name}")),
                message: format!("tunnel name `{name}` must not be empty or hold whitespace"),
            });
        }
        if t.alias.is_empty() || t.alias.starts_with('-') || has_ws_or_ctrl(&t.alias) {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "alias"),
                message: format!(
                    "tunnel `{name}` `alias` must be non-empty, not start with `-`, and hold no whitespace"
                ),
            });
        }
        if t.port == 0 {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "port"),
                message: format!("tunnel `{name}` `port` must be non-zero"),
            });
        }
        if let Some(other) = ports.insert(t.port, name.as_str()) {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "port"),
                message: format!("tunnel `{name}` shares local port {} with `{other}`", t.port),
            });
        }
        if t.remote_port == 0 {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "remote_port"),
                message: format!("tunnel `{name}` `remote_port` must be non-zero"),
            });
        }
        if !web_url(&t.url) {
            return Err(ConfigError::Value {
                line: key_line(text, &table, "url"),
                message: format!("tunnel `{name}` `url` must be an `http://` or `https://` URL with no whitespace"),
            });
        }
    }
    Ok(())
}

pub(crate) fn caches(text: &str, config: &mut mork_types::config::MorkConfig) -> Result<(), ConfigError> {
    use std::path::Path;
    let folders = &config.caches;
    for (key, entries) in [("caches", folders), ("cache_files", &config.cache_files)] {
        for name in entries {
            let invalid = name.split('/').any(|p| matches!(p, "" | "." | "..") || p.contains('\0'));
            let under_file =
                Path::new(name).ancestors().skip(1).any(|p| config.cache_files.iter().any(|f| Path::new(f) == p));
            if invalid || under_file || (key == "cache_files" && folders.contains(name)) {
                return Err(ConfigError::Value {
                    line: key_line(text, &["mork"], key),
                    message: format!("invalid or conflicting {key} entry: {name:?}"),
                });
            }
        }
    }
    let folders = folders.clone();
    for entries in [&mut config.cache_files, &mut config.caches] {
        entries
            .retain(|entry| !Path::new(entry).ancestors().skip(1).any(|p| folders.iter().any(|f| Path::new(f) == p)));
        entries.sort();
        entries.dedup();
    }
    Ok(())
}

fn check_domains(text: &str, table: &[&str], entries: &[String]) -> Result<(), ConfigError> {
    for entry in entries {
        if destination(entry, Some(443)).is_none() {
            return Err(ConfigError::Value {
                line: key_line(text, table, "domains"),
                message: format!("invalid domains entry {entry:?} in {}: expected host or host:port", table.join(".")),
            });
        }
    }
    Ok(())
}

pub(crate) fn destination(entry: &str, default: Option<u16>) -> Option<(&str, u16)> {
    let (host, suffix) = if let Some(rest) = entry.strip_prefix('[') {
        let (ip, port) = rest.split_once(']')?;
        ip.parse::<std::net::Ipv6Addr>().ok()?;
        (ip, port)
    } else {
        let cut = entry.find(':').unwrap_or(entry.len());
        let (host, suffix) = entry.split_at(cut);
        if !hostname(host) {
            return None;
        }
        (host, suffix)
    };
    if suffix.is_empty() {
        return Some((host, default?));
    }
    let digits = suffix.strip_prefix(':')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((host, digits.parse::<u16>().ok().filter(|p| *p > 0)?))
}

fn hostname(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[cfg(test)]
mod domain_tests {
    use super::*;

    #[test]
    fn validates_configured_domains() {
        let valid = ["registry.example", "registry.example:8443", "[::1]:443"].map(str::to_owned);
        assert!(check_domains("", &["mork"], &valid).is_ok());
        for bad in ["", "bad host", "*.example", "name:0", "name:65536", "a/b", "https://name", "[bad]"] {
            assert!(check_domains("", &["mork"], &[bad.to_owned()]).is_err(), "{bad}");
        }
    }

    #[test]
    fn web_urls_need_a_host_in_any_script() {
        let good =
            ["https://büro.example/", "http://[::1]:8080/status", "http://127.0.0.1:8080/s", "https://u@example.com."];
        for url in good {
            assert!(web_url(url), "{url}");
        }
        let hostless = ["https://", "https://?q=1", "https:///status", "http://#top", "https://:8080/status"];
        let unnamed = ["https://user@/status", "https://./status", "https://../status", "http://[bad]/"];
        let ports = ["https://example.com:0/status", "https://example.com:99999/", "https://example.com:abc/"];
        let other = ["ftp://example.com/", "https://bad host/", "https://a\u{7}b/", "https://-a.example/"];
        for url in [hostless.as_slice(), &unnamed, &ports, &other].concat() {
            assert!(!web_url(url), "{url}");
        }
        let text = r#"
[mork]
[git]
author = "T <t@e.invalid>"
[projects.ex]
repo = "/r"
board = { kind = "markdown", path = "/b" }
test = "t"
[projects.ex.tickets]
kind = "azure-devops"
token = "/cred"
api = "https://example.invalid/api"
page = "https://bücher.example/tickets"
[tunnels.prod]
alias = "prod-box"
port = 4000
remote_port = 9000
url = "https://büro.example/"
"#;
        let config = crate::config::parse(text).unwrap();
        assert_eq!(config.projects["ex"].tickets.as_ref().unwrap().page(), "https://bücher.example/tickets");
        assert_eq!(config.tunnels["prod"].url, "https://büro.example/");
    }

    #[test]
    fn a_plat_store_must_be_absolute() {
        let config = |store: &str| {
            crate::config::parse(&format!(
                "[mork]\n[git]\nauthor = \"T <t@e.invalid>\"\n[projects.ex]\nrepo = \"/r\"\n\
                 board = {{ kind = \"markdown\", path = \"/b\" }}\ntest = \"t\"\nplat_store = \"{store}\"\n"
            ))
        };
        assert_eq!(config("/maps/ex").unwrap().projects["ex"].plat_store.as_deref(), Some("/maps/ex"));
        let refused = config("maps/ex").unwrap_err().to_string();
        assert_eq!(refused, "line 8: project ex plat_store must be an absolute path");
    }
}
