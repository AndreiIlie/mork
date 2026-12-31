//! The synchronous PreToolUse decision passed to Claude on its command line.

use std::io::Read;

use serde_json::Value;

const INVALID: &str = "Cannot verify the Claude tool request.";
const NO_SUBAGENTS: &str =
    "Built-in subagents are not allowed. Delegate with `mork ctl spawn`, and never wait on hidden work.";

/// Refuses Claude's `Agent` tool on every seat, one whose own tools list names it included. An error refuses the tool
/// call, including when its input cannot be checked.
pub fn no_subagents(reader: impl Read) -> Result<(), &'static str> {
    let event: Value = serde_json::from_reader(reader).map_err(|_| INVALID)?;
    if event["tool_name"] == "Agent" { Err(NO_SUBAGENTS) } else { Err(INVALID) }
}
