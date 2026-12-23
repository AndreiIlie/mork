use mork_types::config::SandboxConfig;

use crate::config::{ConfigError, key_line};

const LEAST_MIB: u64 = 512;

/// Refuses a `[projects.<name>.sandbox]` whose limits `sbx` wouldn't take as they are written.
pub(crate) fn check(text: &str, name: &str, sandbox: &SandboxConfig) -> Result<(), ConfigError> {
    let (key, message) = if sandbox.cpus == 0 {
        ("cpus", "`cpus` must be a whole number of at least 1")
    } else if mib(&sandbox.memory).is_none_or(|m| m < LEAST_MIB) {
        ("memory", "`memory` must be a size such as `4g` or `512m`, at least `512m`")
    } else {
        return Ok(());
    };
    let line = key_line(text, &["projects", name, "sandbox"], key);
    Err(ConfigError::Value { line, message: format!("project `{name}`'s sandbox: {message}") })
}

fn mib(memory: &str) -> Option<u64> {
    let (digits, unit) = match memory.strip_suffix('g') {
        Some(digits) => (digits, 1024),
        None => (memory.strip_suffix('m')?, 1),
    };
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse::<u64>().ok()?.checked_mul(unit)).flatten()
}
