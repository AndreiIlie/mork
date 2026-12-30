use mork_types::config::ProjectConfig;

use crate::config::{ConfigError, key_line};

pub(crate) const INVALID_IMAGE: &str = "`image` must name a local Docker image, with no whitespace";

/// Whether `image` can name a local Docker image in `[projects.<name>.container]`.
pub(crate) fn valid_image(image: &str) -> bool {
    !image.is_empty() && !image.starts_with('-') && !image.contains(char::is_whitespace)
}

/// Refuses a `[projects.<name>.container]` whose image can't be a local one's name, or beside a `sandbox` section.
pub(crate) fn check(text: &str, name: &str, project: &ProjectConfig) -> Result<(), ConfigError> {
    let Some(container) = &project.container else { return Ok(()) };
    let message = if !valid_image(&container.image) {
        INVALID_IMAGE
    } else if project.sandbox.is_some() {
        "a project has either a `container` or a `sandbox` section, not both"
    } else {
        return Ok(());
    };
    let line = key_line(text, &["projects", name, "container"], "image");
    Err(ConfigError::Value { line, message: format!("project `{name}`'s container: {message}") })
}
