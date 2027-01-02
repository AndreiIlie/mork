//! The command catalog (1.13): one declaration per command drives strict parsing (1.6.6), `mork ctl`'s
//! subcommands (1.7.1) and `core`'s dispatch to the concern that decides it.

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Str,
    U64,
    /// A whole number, or a name or text (`plan`'s deliverable, `plan.task`'s task).
    Pick,
    Bool,
    StrList,
    StrOrList,
    /// A JSON object (`door`'s `params`).
    Object,
    /// A list of JSON objects (a PA room's `quotes`).
    ObjectList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub ty: FieldType,
    pub optional: bool,
}

/// The concern of `core` that decides a command, or the engine, which answers it itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// Its reads, builds, pins, reloads and door calls: never decided in `core`.
    Engine,
    /// Merging.
    Queue,
    /// The door's asks.
    Door,
    /// A card's run, from its start to its end.
    Lifecycle,
    /// Review cards, and our cards' PR reviews.
    Reviews,
    /// Messages, asks, and what the operator hands the orchestrators.
    Messages,
    /// Seats: children, their models and sessions.
    Agents,
    /// The boards' card files.
    Board,
    /// Reads of the state.
    Views,
    /// The shared memory and the projects' notes.
    Memory,
    /// Held outward actions.
    Maintenance,
    /// The PA rooms: decided in `core` on the records the engine reads for the one command.
    Rooms,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub area: Area,
    pub fields: &'static [Field],
    /// It acts on nothing outward, so a reload under way doesn't refuse it (1.8.6.2).
    pub read: bool,
}

const fn req(name: &'static str, ty: FieldType) -> Field {
    Field { name, ty, optional: false }
}
const fn opt(name: &'static str, ty: FieldType) -> Field {
    Field { name, ty, optional: true }
}
const fn cmd(name: &'static str, area: Area, fields: &'static [Field]) -> CommandSpec {
    CommandSpec { name, area, fields, read: false }
}
const fn read(name: &'static str, area: Area, fields: &'static [Field]) -> CommandSpec {
    CommandSpec { name, area, fields, read: true }
}

use Area::{Agents, Board, Door, Engine, Lifecycle, Maintenance, Memory, Messages, Queue, Reviews, Rooms, Views};
use FieldType::{Bool, Object, ObjectList, Pick, Str, StrList, StrOrList, U64};

/// Every command with its deciding area and fields, the reads among them.
pub const CATALOG: &[CommandSpec] = &[
    read("watch", Engine, &[req("places", StrList), opt("tail", U64), opt("full", Bool)]),
    read("hook", Engine, &[]),
    read("wakes", Engine, &[]),
    read(
        "history",
        Engine,
        &[req("place", Str), opt("before", U64), opt("count", U64), opt("turns", Bool), opt("full", Bool)],
    ),
    read("history.search", Engine, &[req("words", Str)]),
    read(
        "history.journal",
        Engine,
        &[
            req("card", Str),
            req("count", U64),
            opt("seq", U64),
            opt("at", U64),
            opt("before", U64),
            opt("kinds", StrList),
        ],
    ),
    read("status", Engine, &[opt("jobs", Bool), opt("all", Bool), opt("card", Str)]),
    read("usage", Engine, &[]),
    read("config", Engine, &[]),
    read("web.key", Engine, &[]),
    cmd("tunnel", Engine, &[req("name", Str), req("open", Bool)]),
    cmd("config.change", Engine, &[req("change", Object)]),
    read("quality", Engine, &[opt("project", Str)]),
    cmd("pool.reset", Agents, &[req("pool", Str), req("timestamp", Str)]),
    cmd("stance", Agents, &[req("pool", Str), req("stance", Str), opt("until-reset", Bool)]),
    read("projects", Views, &[]),
    cmd("lookback", Lifecycle, &[req("project", Str), opt("read", Str)]),
    cmd("build", Engine, &[req("commit", Str)]),
    cmd("pin", Engine, &[req("commit", Str)]),
    cmd("reload", Engine, &[opt("target", Str)]),
    cmd("say.image", Engine, &[req("image", Str), req("data", Str)]),
    cmd(
        "say",
        Messages,
        &[
            req("place", Str),
            opt("to", Str),
            req("text", Str),
            opt("images", StrList),
            opt("kind", Str),
            opt("delivery", Str),
            opt("ask", Str),
            opt("choice", U64),
        ],
    ),
    cmd("message.send-now", Messages, &[req("place", Str), req("seq", U64)]),
    cmd("dm", Agents, &[req("card", Str), req("role", Str)]),
    cmd(
        "spawn",
        Agents,
        &[req("card", Str), req("role", Str), req("task", Str), req("difficulty", Str), opt("topic", Str)],
    ),
    cmd("ack", Messages, &[req("ask", Str)]),
    cmd(
        "start",
        Lifecycle,
        &[
            req("card", Str),
            opt("mode", Str),
            opt("visual", Bool),
            req("difficulty", Str),
            opt("carries", StrList),
            opt("fixes", Str),
        ],
    ),
    cmd("approve", Lifecycle, &[req("card", Str), opt("ask", Str)]),
    cmd("brief", Lifecycle, &[req("card", Str), opt("words", Str)]),
    cmd("merge", Queue, &[req("card", Str)]),
    cmd("stop", Lifecycle, &[opt("card", Str), opt("agent", Str)]),
    cmd("resume", Lifecycle, &[opt("card", Str), opt("agent", Str)]),
    cmd("fresh", Agents, &[req("agent", Str)]),
    cmd(
        "pick",
        Agents,
        &[req("agent", Str), opt("model", Str), opt("effort", Str), opt("cli", Str), opt("account", Str)],
    ),
    cmd("close", Lifecycle, &[req("card", Str), req("why", Str), opt("fault", Str)]),
    cmd("done", Lifecycle, &[req("card", Str)]),
    cmd("preview", Lifecycle, &[req("card", Str), opt("action", Str)]),
    cmd("demo", Lifecycle, &[req("card", Str)]),
    read("prs", Views, &[req("project", Str)]),
    cmd("review", Reviews, &[req("project", Str), req("pr", U64), req("difficulty", Str)]),
    cmd("review.merge", Reviews, &[req("project", Str), req("pr", U64), req("difficulty", Str)]),
    cmd("review.branch", Reviews, &[req("project", Str), req("branch", Str), req("difficulty", Str)]),
    cmd("post", Reviews, &[req("card", Str)]),
    cmd("resolve", Reviews, &[req("card", Str), req("n", U64), opt("declined", Bool), opt("dropped", Str)]),
    cmd("answer", Reviews, &[req("card", Str), req("n", U64), req("text", Str)]),
    cmd("reword", Reviews, &[req("card", Str), req("n", U64), opt("summary", Str), opt("proof", Str)]),
    cmd("rereview", Reviews, &[req("card", Str), opt("difficulty", Str)]),
    cmd("triage", Reviews, &[req("card", Str), opt("fix", StrList), opt("decline", StrList), opt("builder", StrList)]),
    cmd("deliverables", Lifecycle, &[req("card", Str), req("names", StrOrList), opt("sketch", Str)]),
    cmd("plan", Lifecycle, &[req("card", Str), req("deliverable", Pick), req("tasks", StrOrList)]),
    cmd("plan.task", Lifecycle, &[req("card", Str), req("deliverable", Pick), req("task", Pick)]),
    read("card.show", Views, &[req("card", Str), opt("full", Bool)]),
    cmd("card.attach", Engine, &[req("card", Str), req("paths", StrList)]),
    cmd("card.attach.file", Engine, &[req("card", Str), req("path", Str), req("data", Str), opt("last", Bool)]),
    cmd("card.detach", Engine, &[req("card", Str), req("names", StrList)]),
    read("card.files", Engine, &[req("card", Str), opt("project", Str), opt("from", U64)]),
    read("findings", Views, &[req("card", Str), opt("full", Bool)]),
    cmd("card.create", Board, &[req("project", Str), req("title", Str), req("description", Str), opt("id", Str)]),
    cmd(
        "card.change",
        Board,
        &[
            req("card", Str),
            opt("note", Str),
            opt("title", Str),
            opt("status", Str),
            opt("priority", Str),
            opt("labels", StrList),
            opt("parent", Str),
            opt("acceptance", Str),
            opt("description", Str),
            opt("decision", Str),
            opt("withdraw", Str),
        ],
    ),
    cmd("card.close", Board, &[req("card", Str), req("as", Str), req("note", Str)]),
    read("actions", Views, &[]),
    cmd("action.retry", Maintenance, &[req("action", Str)]),
    cmd("action.drop", Maintenance, &[req("action", Str)]),
    cmd("action.done", Maintenance, &[req("action", Str), req("note", Str)]),
    cmd("door", Engine, &[req("target", Str), req("op", Str), req("params", Object)]),
    read("door.file", Engine, &[req("action", Str), req("offset", U64)]),
    cmd("door.once", Door, &[req("ask", Str)]),
    cmd("door.no", Door, &[req("ask", Str)]),
    read("door.help", Engine, &[opt("target", Str)]),
    cmd("give", Messages, &[req("ask", Str)]),
    cmd("opinion", Messages, &[req("ask", Str)]),
    cmd("visual", Lifecycle, &[req("card", Str), opt("off", Bool)]),
    cmd("memory.read", Memory, &[req("memory", Str), req("name", Str)]),
    read("memory.search", Memory, &[req("words", Str), opt("full", Bool)]),
    cmd(
        "memory.write",
        Memory,
        &[req("memory", Str), req("name", Str), req("description", Str), req("text", Str), opt("new", Bool)],
    ),
    cmd("memory.delete", Memory, &[req("memory", Str), req("name", Str)]),
    read("memory.stats", Memory, &[opt("memory", Str), opt("full", Bool)]),
    cmd(
        "notes.add",
        Memory,
        &[
            req("kind", Str),
            req("text", Str),
            opt("file", StrOrList),
            opt("title", Str),
            opt("line", U64),
            opt("why", Str),
            opt("project", Str),
        ],
    ),
    read("notes", Memory, &[req("project", Str)]),
    cmd("notes.delete", Memory, &[req("project", Str), req("ids", StrList)]),
    cmd("orchestrator.review", Messages, &[req("section", Str), req("target", Str)]),
    cmd("room.open", Rooms, &[req("room", Str), req("title", Str), req("projects", StrList)]),
    read("room.list", Rooms, &[]),
    read(
        "room.show",
        Rooms,
        &[req("room", Str), opt("list", Str), opt("before", U64), opt("after", U64), opt("at", U64), opt("count", U64)],
    ),
    cmd(
        "room.draft",
        Rooms,
        &[
            req("room", Str),
            req("base", U64),
            req("text", Str),
            opt("point", Str),
            opt("selection", Object),
            opt("quotes", ObjectList),
            opt("references", ObjectList),
        ],
    ),
    cmd("room.reading", Rooms, &[req("room", Str), req("message", Str), req("offset", U64), opt("following", Bool)]),
    cmd(
        "room.send",
        Rooms,
        &[
            req("room", Str),
            req("message", Str),
            req("text", Str),
            opt("draft", U64),
            opt("point", Str),
            opt("project", Str),
            opt("quotes", ObjectList),
            opt("references", ObjectList),
        ],
    ),
    cmd(
        "room.decide",
        Rooms,
        &[
            req("room", Str),
            req("decision", Str),
            req("text", Str),
            opt("point", Str),
            opt("message", Str),
            opt("project", Str),
            opt("source", Object),
        ],
    ),
    cmd(
        "room.point",
        Rooms,
        &[req("room", Str), req("point", Str), req("text", Str), opt("project", Str), opt("source", Object)],
    ),
    cmd("room.take", Rooms, &[req("room", Str), req("request", Str)]),
    cmd(
        "room.reply",
        Rooms,
        &[req("room", Str), req("message", Str), req("text", Str), opt("requests", StrList), opt("entries", StrList)],
    ),
    cmd("room.end", Rooms, &[req("room", Str), req("outcome", Str), req("requests", StrList)]),
];

/// Finds a command by name.
pub fn find(name: &str) -> Option<&'static CommandSpec> {
    CATALOG.iter().find(|c| c.name == name)
}

/// Why a command is invalid, naming the field (1.6.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: String,
    pub message: String,
}

fn invalid(field: &str, message: String) -> Invalid {
    Invalid { field: field.to_owned(), message }
}

fn type_ok(v: &Value, ty: FieldType) -> bool {
    match ty {
        FieldType::Str => v.is_string(),
        FieldType::U64 => v.is_u64(),
        FieldType::Pick => v.is_u64() || v.is_string(),
        FieldType::Bool => v.is_boolean(),
        FieldType::StrList => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        FieldType::StrOrList => v.is_string() || type_ok(v, FieldType::StrList),
        FieldType::Object => v.is_object(),
        FieldType::ObjectList => v.as_array().is_some_and(|a| a.iter().all(Value::is_object)),
    }
}

/// The expected type, in words.
pub fn type_name(ty: FieldType) -> &'static str {
    match ty {
        FieldType::Str => "a string",
        FieldType::U64 => "a whole number from 0",
        FieldType::Pick => "a number from 1, or a name",
        FieldType::Bool => "a boolean",
        FieldType::StrList => "a list of strings",
        FieldType::StrOrList => "a string or a list of strings",
        FieldType::Object => "a JSON object",
        FieldType::ObjectList => "a JSON list of objects",
    }
}

/// Formats the arguments shown beside a slash command in web command help.
pub fn slash_fields(spec: &CommandSpec) -> String {
    spec.fields
        .iter()
        .map(|f| {
            let list = if f.ty == FieldType::StrList { "…" } else { "" };
            if f.optional && f.ty == FieldType::Bool {
                format!("[--{}]", f.name)
            } else if f.optional {
                format!("[--{} <{}{list}>]", f.name, f.name)
            } else if f.name == "difficulty" {
                "--difficulty <difficulty>".to_owned()
            } else {
                format!("<{}{list}>", f.name)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text field that `mork ctl` can fill from a file, and its flag.
pub fn file_input(spec: &CommandSpec) -> Option<(&'static str, &'static str)> {
    match spec.name {
        "spawn" => Some(("task", "--task-file")),
        "say" | "room.draft" | "room.send" | "room.reply" => Some(("text", "--text-file")),
        _ => None,
    }
}

/// A command's signature as `mork ctl` takes it: its name, its required fields in order, then
/// its optional ones. Help, the API index and the reference all show this one line (fac-14).
pub fn signature(spec: &CommandSpec) -> String {
    let mut line = format!("mork ctl {}", spec.name);
    for f in spec.fields {
        let t = type_name(f.ty);
        line.push_str(&if let Some((field, flag)) = file_input(spec)
            && field == f.name
        {
            format!(" (<{field}: {t}> | {flag} <path, or - for stdin>)")
        } else if spec.name == "say" && f.name == "kind" {
            " [--kind <request|response|update> (required for agents)]".to_owned()
        } else if spec.name == "say" && f.name == "choice" {
            " [--choice <a whole number from 1>]".to_owned()
        } else if f.optional && f.ty == FieldType::Bool {
            format!(" [--{}]", f.name)
        } else if f.optional {
            format!(" [--{} <{t}>]", f.name)
        } else if f.name == "difficulty" {
            format!(" --difficulty <{t}>")
        } else {
            format!(" <{}: {t}>", f.name)
        });
    }
    line
}

/// Checks a command object (`{"<name>": {fields…}}`) against the catalog. An unknown
/// command, an unknown or missing field, or a value of the wrong type is refused.
pub fn validate(cmd: &Value) -> Result<&'static CommandSpec, Invalid> {
    let obj = cmd.as_object().ok_or_else(|| invalid("cmd", "the command must be an object".into()))?;
    if obj.len() != 1 {
        return Err(invalid("cmd", "the command must name exactly one command".into()));
    }
    let Some((name, body)) = obj.iter().next() else { return Err(invalid("cmd", "no command".into())) };
    let spec = find(name).ok_or_else(|| invalid("cmd", format!("unknown command `{name}`")))?;
    let fields = body.as_object().ok_or_else(|| invalid(name, format!("`{name}` takes an object of fields")))?;
    if name == "close" && fields.get("fault").and_then(Value::as_str) == Some("planner") {
        return Err(invalid("fault", "use foreman, builder, review or none".into()));
    }
    for key in fields.keys() {
        if !spec.fields.iter().any(|f| f.name == key) {
            return Err(invalid(key, format!("`{name}` has no field `{key}`")));
        }
    }
    for f in spec.fields {
        match fields.get(f.name) {
            None if !f.optional => return Err(invalid(f.name, format!("`{name}` needs `{}`", f.name))),
            Some(v) if !type_ok(v, f.ty) => {
                return Err(invalid(f.name, format!("`{}` must be {}", f.name, type_name(f.ty))));
            }
            _ => {}
        }
    }
    Ok(spec)
}
