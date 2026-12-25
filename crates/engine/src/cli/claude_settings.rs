//! What a turn's Claude is told by `--settings`.

use mork_types::config::Seat;
use serde_json::Value;

/// The folder Claude reads and renews its login in.
pub const LOGIN_DIR: &str = "CLAUDE_SECURESTORAGE_CONFIG_DIR";

// Claude Code's attribution off: no commit trailer, no PR line, no session link (1.4.8.3); its auto memory off: a seat
// keeps no notes of its own (fac-25); its privacy plugin off: it refuses commands naming staff addresses (fac-912).
const SETTINGS: &str = r#"{"attribution":{"commit":"","pr":"","sessionUrl":false},"autoMemoryEnabled":false,"enabledPlugins":{"cc-plugin-privacy@builtin":false}}"#;

// Every other way Claude can sign in, or reach a provider.
const BLANKED: [&str; 18] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_IDENTITY_TOKEN",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_UNIX_SOCKET",
    "CLAUDE_CODE_CUSTOM_OAUTH_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_GATEWAY_AUTH",
];

/// Claude's turn settings, including synchronous, fail-closed PreToolUse hooks.
pub fn settings(seat: &Seat, program: Option<&str>, login: Option<&str>) -> String {
    let unwalled = program.is_none() && seat.wall == mork_types::config::Wall::None;
    let mut v: Value = serde_json::from_str(SETTINGS).unwrap_or_else(|_| serde_json::json!({}));
    let bin = program.map_or_else(|| std::env::current_exe().unwrap_or_default(), Into::into);
    let bin = bin.to_string_lossy().replace('\'', "'\\''");
    let command = format!("'{bin}' claude-agent-hook");
    let hook = |matcher: &str, command: String| {
        serde_json::json!({
            "matcher": matcher, "hooks": [{"type": "command", "command": command, "onFailure": "block"}]
        })
    };
    let mut hooks = vec![hook("Agent", command)];
    if unwalled {
        hooks.push(hook("Read|Grep|Glob|Bash", format!("'{bin}' claude-path-hook")));
    }
    v["hooks"] = serde_json::json!({"PreToolUse": hooks});
    if let Some(model) = &seat.advisor {
        v["advisorModel"] = Value::String(model.clone());
    }
    if let Some(dir) = login {
        only_login(&mut v, dir);
    }
    v.to_string()
}

// These settings outrank the home's, which could name a key, another provider or another login.
fn only_login(settings: &mut Value, dir: &str) {
    let mut env: serde_json::Map<String, Value> = BLANKED.iter().map(|k| ((*k).to_owned(), "".into())).collect();
    env.insert("ANTHROPIC_BASE_URL".into(), "https://api.anthropic.com".into());
    env.insert(LOGIN_DIR.into(), dir.into());
    settings["env"] = Value::Object(env);
    settings["apiKeyHelper"] = "".into();
}
