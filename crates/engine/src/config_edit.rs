mod arrays;
mod document;

pub(crate) use arrays::toml_string;
pub(crate) mod tunnels;
mod view;

use crate::{config, files, secrets::Secrets};
use document::Result;
use mork_types::config::view::{ConfigChange, ConfigField, ConfigSection, ConfigValue, ConfigView, FieldChange};
use mork_types::config::{Config, Ports};
use std::fs;
use std::path::Path;
use toml_edit::Value;

pub(crate) const STALE: &str = "mork.toml changed on disk since Mork started. Reload Mork to edit it here.";
const WITHHELD: &str = "Withheld: it holds a secret Mork knows. Edit it in mork.toml.";

pub(crate) fn read(c: &Config, secrets: &Secrets, stale: bool) -> ConfigView {
    view::build(c, secrets, stale)
}

fn locate<'a>(v: &'a ConfigView, change: &ConfigChange) -> Result<&'a ConfigSection> {
    v.sections
        .iter()
        .find(|s| s.section == change.section && s.project == change.project)
        .ok_or_else(|| "Unknown settings section.".into())
}

fn compared<'a>(section: &'a ConfigSection, key: &str, update: &FieldChange) -> Result<&'a ConfigField> {
    let Some(field) = section.fields.iter().find(|f| f.key == key) else {
        let switched = (key == "checks" && section.fields.iter().any(|f| f.key.starts_with("checks.")))
            || (key.starts_with("checks.") && section.fields.iter().any(|f| f.key == "checks"));
        if switched {
            return Err(
                "checks changed in another window since this page read it. Check the current setting and save again."
                    .into(),
            );
        }
        return Err("Unknown setting.".into());
    };
    let current = field.value.as_ref().ok_or(WITHHELD)?;
    if current != &update.read {
        let current = match current {
            ConfigValue::Text(s) => s.clone(),
            other => serde_json::to_string(other).map_err(|_| "Could not read setting.")?,
        };
        return Err(format!(
            "{key} changed to {current} in another window since this page read it. Your edit is kept: check it and save again."
        ));
    }
    Ok(field)
}

fn array(key: &str, list: &[String], global: bool) -> Result<Value> {
    let mut array = toml_edit::Array::new();
    for raw in list {
        if key == "domains" {
            array.push(raw.as_str());
            continue;
        }
        let port = Ports::parse(raw)?;
        if port.from == port.to {
            array.push(i64::from(port.from));
        } else if global {
            return Err("Global ports must be individual port numbers.".into());
        } else {
            array.push(format!("{}-{}", port.from, port.to));
        }
    }
    Ok(Value::Array(array))
}

fn toml_value(key: &str, value: &ConfigValue, global: bool) -> Result<Value> {
    match value {
        ConfigValue::Entries(items) if matches!(key, "ports" | "host_ports" | "domains") => array(key, items, global),
        ConfigValue::Text(s)
            if matches!(
                key,
                "mode" | "checks" | "command" | "folder" | "colleague_review" | "memory_high" | "alias" | "url"
            ) =>
        {
            Ok(s.as_str().into())
        }
        ConfigValue::Text(s) if matches!(key, "port" | "remote_port") => {
            Ok(Value::from(i64::from(s.parse::<u16>().map_err(|_| "Enter a port from 1 to 65535.")?)))
        }
        ConfigValue::Text(s) if key == "auto_open" => {
            Ok(Value::from(s.parse::<bool>().map_err(|_| "Choose On or Off.")?))
        }
        ConfigValue::Text(s) => s.parse::<i64>().map(Value::from).map_err(|_| format!("{key} must be a whole number.")),
        _ => Err("Wrong value for this setting.".into()),
    }
}

fn ordinary(s: &mut String, section: &ConfigSection, field: &ConfigField, v: &ConfigValue) -> Result<()> {
    let mut path = match (section.project.as_deref(), section.section.strip_prefix("tunnel.")) {
        (Some(name), _) => vec!["projects", name],
        (_, Some(name)) => vec!["tunnels", name],
        _ if section.section == "slice" => vec!["slice"],
        _ => vec!["mork"],
    };
    path.extend(field.key.split('.'));
    let key = path.last().copied().ok_or("Unknown setting.")?;
    let default = field.default.as_ref() == Some(v);
    let value = if default { None } else { Some(toml_value(key, v, section.project.is_none())?) };
    document::set(s, &path, value)?;
    // Removing its last dotted key must still leave the required mork table.
    if path[0] == "mork" && document::doc(s)?.as_table().get("mork").is_none() {
        document::set(s, &["mork"], Some(Value::InlineTable(Default::default())))?;
    }
    Ok(())
}

fn apply(s: &mut String, section: &ConfigSection, field: &ConfigField, edit: &FieldChange) -> Result<()> {
    if std::mem::discriminant(&edit.read) != std::mem::discriminant(&edit.value) {
        return Err("Wrong value for this setting.".into());
    }
    ordinary(s, section, field, &edit.value)
}

fn clear_auto_thresholds(text: &mut String, section: &ConfigSection, change: &ConfigChange) -> Result<()> {
    let Some(project) = &section.project else { return Ok(()) };
    for read in mork_types::lookback::Read::ALL {
        let name = read.spec().name;
        let prefix = format!("passes.{name}");
        let Some(mode) = change.fields.get(&format!("{prefix}.mode")) else { continue };
        if mode.read == mode.value || !matches!(&mode.value, ConfigValue::Text(v) if v == "auto") {
            continue;
        }
        for key in ["landings", "edits", "notes", "days"] {
            let field = section.fields.iter().find(|f| f.key == format!("{prefix}.{key}"));
            field.and_then(|f| f.value.as_ref()).ok_or(WITHHELD)?;
            document::set(text, &["projects", project, "passes", name, key], None)?;
        }
    }
    Ok(())
}

fn candidate(text: &str, cfg: &Config, change: &ConfigChange, secrets: &Secrets) -> Result<(String, Config)> {
    let view = read(cfg, secrets, false);
    let section = locate(&view, change)?;
    let mut text = text.to_owned();
    apply_settings(&mut text, section, change)?;
    let cfg = config::parse(&text).map_err(|e| e.to_string())?;
    Ok((text, cfg))
}

fn apply_settings(text: &mut String, section: &ConfigSection, change: &ConfigChange) -> Result<()> {
    clear_auto_thresholds(text, section, change)?;
    let mut rename = None;
    for (key, edit) in &change.fields {
        let field = compared(section, key, edit)?;
        if edit.value == edit.read {
            continue;
        }
        if let Some(old) = section.section.strip_prefix("tunnel.")
            && key == "name"
        {
            let ConfigValue::Text(new) = &edit.value else { return Err("Wrong value for this setting.".into()) };
            rename = Some((old, new));
        } else {
            apply(text, section, field, edit)?;
        }
    }
    if let Some((old, new)) = rename {
        tunnels::rename(text, old, new)?;
    }
    if let Some(project) = &change.project
        && change.fields.keys().any(|key| key.starts_with("checks."))
    {
        prune_empty_legacy_checks(text, project)?;
    }
    Ok(())
}

// Clearing the remaining non-empty legacy field leaves the other field as ""; remove empty keys before pruning.
fn prune_empty_legacy_checks(text: &mut String, project: &str) -> Result<()> {
    let path = ["projects", project, "checks"];
    let parsed = document::doc(text.as_str())?;
    let empty_keys: Vec<String> = document::item(parsed.as_item(), &path)
        .and_then(|v| v.as_table_like())
        .filter(|t| t.iter().all(|(_, item)| item.as_str().is_some_and(str::is_empty)))
        .map(|t| t.iter().map(|(k, _)| k.to_owned()).collect())
        .unwrap_or_default();
    for key in empty_keys {
        document::set(text, &["projects", project, "checks", key.as_str()], None)?;
    }
    document::prune(text, &path)
}

pub(crate) fn save(
    path: &Path,
    loaded: &str,
    cfg: &Config,
    change: &ConfigChange,
    secrets: &Secrets,
    prepare: impl FnOnce(&Config) -> Result<()>,
) -> Result<(String, Config)> {
    let real = path.canonicalize().map_err(|_| STALE)?;
    let folder = fs::File::open(real.parent().ok_or("Missing config directory.")?)
        .map_err(|_| "Cannot open the config directory.")?;
    let _lock = crate::init::lock(folder)?;
    let current = fs::read_to_string(&real).map_err(|_| STALE)?;
    if current != loaded {
        return Err(STALE.into());
    }
    let (text, config) = candidate(&current, cfg, change, secrets).map_err(|e| secrets.mask(&e))?;
    if text != current {
        let permissions = real.metadata().map_err(|_| "Cannot read mork.toml permissions.")?.permissions();
        prepare(&config)?;
        files::write_whole_preserving(&real, text.as_bytes(), permissions).map_err(|_| "Could not write mork.toml.")?;
    }
    Ok((text, config))
}
