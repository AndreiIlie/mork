use mork_types::config::Config;
use mork_types::config::view::{ConfigChange, ConfigSection, ConfigValue};
use toml_edit::Value;

use super::{compared, document};

pub(super) fn edit(
    text: &mut String,
    section: &ConfigSection,
    change: &ConfigChange,
    name: &str,
) -> Result<(), String> {
    let mut renamed = None;
    for (key, update) in &change.fields {
        compared(section, key, update)?;
        if update.read == update.value {
            continue;
        }
        let ConfigValue::Text(raw) = &update.value else { return Err("Wrong value for this setting.".into()) };
        let value = match key.as_str() {
            "name" => {
                renamed = Some(raw);
                continue;
            }
            "alias" | "url" => Value::from(raw.as_str()),
            "port" | "remote_port" => {
                Value::from(i64::from(raw.parse::<u16>().map_err(|_| "Enter a port from 1 to 65535.")?))
            }
            "auto_open" => Value::from(raw.parse::<bool>().map_err(|_| "Choose On or Off.")?),
            _ => return Err("Unknown tunnel field.".into()),
        };
        let value = (key != "auto_open" || value.as_bool() == Some(true)).then_some(value);
        document::set(text, &["tunnels", name, key], value)?;
    }
    if let Some(new) = renamed {
        rename(text, name, new)?;
    }
    Ok(())
}

fn rename(text: &mut String, old: &str, new: &str) -> Result<(), String> {
    let parsed = document::doc(text)?;
    if document::item(parsed.as_item(), &["tunnels", new]).is_some() {
        return Err("That tunnel name is already in use.".into());
    }
    let parent = parsed.get("tunnels").and_then(|v| v.as_table_like()).ok_or("Missing tunnels table.")?;
    let table = parent.get(old).and_then(|i| i.as_table_like()).ok_or("Unknown tunnel.")?;
    if !table.is_dotted()
        && let Some(span) = parent.key(old).and_then(|k| k.span())
    {
        text.replace_range(span, &toml_edit::Key::new(new).to_string());
        return Ok(());
    }
    // A dotted definition repeats the name in each field's key.
    let fields = table
        .iter()
        .map(|(key, item)| {
            let span = item.span().ok_or("Could not locate the tunnel field.")?;
            let value = text[span].parse::<Value>().map_err(|_| "Invalid tunnel field.")?;
            Ok((key.to_owned(), value))
        })
        .collect::<Result<Vec<_>, String>>()?;
    for (key, value) in fields {
        document::set(text, &["tunnels", old, &key], None)?;
        document::set(text, &["tunnels", new, &key], Some(value))?;
    }
    document::prune(text, &["tunnels", old])
}

pub(crate) fn new_name<'a>(cfg: &'a Config, change: &'a ConfigChange) -> Option<(&'a str, &'a str)> {
    let old = change.section.strip_prefix("tunnel.")?;
    let new = change
        .fields
        .get("name")
        .and_then(|u| match &u.value {
            ConfigValue::Text(s) => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or(old);
    cfg.tunnels.contains_key(new).then_some((old, new))
}
