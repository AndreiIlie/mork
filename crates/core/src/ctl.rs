//! The words after `mork ctl` and `mork manual`, read the same way on a socket and through a sandbox's relay: a text
//! to print, or a command to send. Subcommands and options come from the catalog, so neither can drift (1.7.1).

mod task_file;

use mork_types::catalog::{CATALOG, CommandSpec, signature};
use serde_json::{Value, json};

use crate::maintenance::manuals;
pub use task_file::Pending;

/// What typed words ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Typed {
    /// Its text goes to standard output, exit 0.
    Print(String),
    /// Its line goes to standard error, exit 2.
    Wrong(String),
    Send(Box<Asked>),
}

/// A command to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    /// The command, null while `file` still holds it.
    pub cmd: Value,
    /// The subcommand typed; none for `--json`.
    pub name: Option<&'static str>,
    pub sent_as: Option<String>,
    pub file: Option<Pending>,
}

/// Reads the words after `mork ctl`.
pub fn read(args: &[String]) -> Typed {
    // `--as orchestrator:<project>`: the command counts as that project's orchestrator's, never the operator's (fac-244).
    let (sent_as, rest) = match args {
        [flag, who, tail @ ..] if flag == "--as" => (Some(who.clone()), tail),
        [flag] if flag == "--as" => return Typed::Wrong("mork ctl --as orchestrator:<project> <command>".into()),
        _ => (None, args),
    };
    let send = |cmd: Value, name, file| Typed::Send(Box::new(Asked { cmd, name, sent_as, file }));
    let name = match rest.first().map(String::as_str) {
        Some("--json") => {
            return match rest.get(1).map(|t| serde_json::from_str::<Value>(t)) {
                Some(Ok(v)) => send(v, None, None),
                _ => Typed::Wrong("mork ctl --json '<command>'".into()),
            };
        }
        None | Some("--help" | "help") => return Typed::Print(commands()),
        Some("search") => return search(&rest[1..]),
        Some(name) => name,
    };
    if name == "door" && rest.iter().any(|a| a == "--help") {
        return door_help(&rest[1..])
            .map_or_else(|| Typed::Print(mork_types::door::help()), |cmd| send(cmd, Some("door.help"), None));
    }
    let Some(spec) = CATALOG.iter().find(|c| c.name == name) else {
        return Typed::Wrong(format!("mork ctl: unknown command `{name}`"));
    };
    if wants_help(spec, &rest[1..]) {
        return Typed::Print(command_help(spec));
    }
    match task_file::prepare(spec, &rest[1..]) {
        Ok(Some(file)) => send(Value::Null, Some(spec.name), Some(file)),
        Ok(None) => match mork_types::words::command(spec, &rest[1..]) {
            Ok(cmd) => send(cmd, Some(spec.name), None),
            Err(e) => Typed::Wrong(e),
        },
        Err(e) => Typed::Wrong(e),
    }
}

/// Reads the words after `mork manual`: the running build's own text (fac-14).
pub fn manual(args: &[String]) -> Typed {
    let names = manuals::names().join(", ");
    match args.first().map(String::as_str) {
        None => Typed::Print(format!("mork manual <name>: {names}\n")),
        Some(name) => manuals::manual(name).map_or_else(
            || Typed::Wrong(format!("mork manual: no manual `{name}`; the manuals are {names}")),
            Typed::Print,
        ),
    }
}

/// The socket's request line for a command, its id 1.
pub fn request_line(cmd: &Value, sent_as: Option<&str>) -> String {
    let mut req = json!({"id": 1, "cmd": cmd});
    if let Some(who) = sent_as {
        req["as"] = json!(who);
    }
    req.to_string()
}

// Its signature from the catalog, then its section of the reference (fac-14).
fn command_help(spec: &CommandSpec) -> String {
    manuals::command_help(spec.name).unwrap_or_else(|| format!("{}\n", signature(spec)))
}

// Skip option values so a flag-shaped value such as `--project --help` stays literal.
fn wants_help(spec: &CommandSpec, args: &[String]) -> bool {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if a == "--help" {
            return true;
        }
        i += task_file::option_width(spec, a);
    }
    false
}

fn search(args: &[String]) -> Typed {
    if args.iter().any(|a| a == "--help") {
        return Typed::Print(manuals::command_help("search").unwrap_or_default());
    }
    let query = args.iter().filter(|a| *a != "--json").map(String::as_str).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Typed::Wrong(manuals::SEARCH_SIGNATURE.into());
    }
    let hits = manuals::search(&query);
    Typed::Print(if args.iter().any(|a| a == "--json") {
        serde_json::to_string(&hits).map(|j| j + "\n").unwrap_or_default()
    } else {
        hits.iter().map(|hit| format!("{}\n  {}\n", hit.signature, hit.snippet)).collect()
    })
}

fn commands() -> String {
    let mut out = "Every command: its required fields in order, then its optional ones as --<field>; boolean flags take no value; list fields accept comma-separated items or a JSON array of strings in one quoted argument, preserving commas inside items. `mork ctl --json '<command>'` sends one exactly as written; `mork ctl <command> --help` gives its reference.\n".to_owned();
    for spec in CATALOG {
        out.push_str(&signature(spec));
        out.push('\n');
    }
    out + manuals::SEARCH_SIGNATURE + "\n"
}

// A target's description is the engine's: `targets.toml` is in no wall.
fn door_help(args: &[String]) -> Option<Value> {
    let target = args.iter().position(|a| a == "--target").and_then(|i| args.get(i + 1));
    target.map(|t| json!({"door.help": {"target": t}}))
}
