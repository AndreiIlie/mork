use mork_types::config::ProjectConfig;

use crate::config::{ConfigError, key_line};

/// Refuses a `[projects.<name>.container]` whose image can't be a local one's name, or beside a `sandbox` section.
pub(crate) fn check(text: &str, name: &str, project: &ProjectConfig) -> Result<(), ConfigError> {
    let Some(container) = &project.container else { return Ok(()) };
    let image = &container.image;
    let message = if image.is_empty() || image.starts_with('-') || image.contains(|c: char| c.is_whitespace()) {
        "`image` must name a local Docker image, with no whitespace"
    } else if project.sandbox.is_some() {
        "a project has either a `container` or a `sandbox` section, not both"
    } else {
        return Ok(());
    };
    let line = key_line(text, &["projects", name, "container"], "image");
    Err(ConfigError::Value { line, message: format!("project `{name}`'s container: {message}") })
}
