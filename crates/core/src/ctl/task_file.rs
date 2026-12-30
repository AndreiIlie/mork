// File options are read where the words were typed, so the engine receives the same text fields as JSON callers.

use mork_types::catalog::{CommandSpec, FieldType, file_input, signature};
use mork_types::protocol::MAX_LINE;
use serde_json::{Value, json};

fn refused(spec: &CommandSpec, why: impl std::fmt::Display) -> String {
    format!("{why}\nusage: {}", signature(spec))
}

/// A command whose text is still to be read, with its other words checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    spec: &'static CommandSpec,
    field: &'static str,
    path: String,
    cmd: Value,
}

/// Checks file arguments before handover so only the running build reads the text.
pub(super) fn prepare(spec: &'static CommandSpec, args: &[String]) -> Result<Option<Pending>, String> {
    let Some((field, flag)) = file_input(spec) else { return Ok(None) };
    let named = format!("--{field}");
    let both = format!("{} takes its {field} in words or from {flag}, not both", spec.name);
    let Some((path, rest)) = split(spec, args, flag, &named, &both).map_err(|e| refused(spec, e))? else {
        return Ok(None);
    };
    if mork_types::words::command(spec, &rest).is_ok_and(|cmd| cmd[spec.name].get(field).is_some()) {
        return Err(refused(spec, both));
    }
    // A leading placeholder cannot fill a dangling option at the end.
    let words: Vec<String> = [named, String::new()].into_iter().chain(rest).collect();
    let cmd = mork_types::words::command(spec, &words).map_err(|e| refused(spec, e))?;
    Ok(Some(Pending { spec, field, path, cmd }))
}

pub(super) fn option_width(spec: &CommandSpec, arg: &str) -> usize {
    let field = arg.strip_prefix("--").and_then(|n| spec.fields.iter().find(|f| f.name == n));
    if field.is_some_and(|f| f.ty != FieldType::Bool) { 2 } else { 1 }
}

// Consume option values as the words parser does so flag-shaped values stay literal.
fn split(
    spec: &CommandSpec,
    args: &[String],
    flag: &str,
    named: &str,
    both: &str,
) -> Result<Option<(String, Vec<String>)>, String> {
    let (mut path, mut rest, mut i, mut inline) = (None, Vec::new(), 0, false);
    while let Some(a) = args.get(i) {
        if a == flag {
            if path.is_some() {
                return Err(format!("name {flag} once"));
            }
            path = Some(args.get(i + 1).ok_or_else(|| format!("{flag} needs a path, or - for stdin"))?.clone());
            i += 2;
            continue;
        }
        inline |= a == named;
        let width = option_width(spec, a);
        rest.extend(args.iter().skip(i).take(width).cloned());
        i += width;
    }
    if inline && path.is_some() {
        return Err(both.into());
    }
    Ok(path.map(|p| (p, rest)))
}

impl Pending {
    /// Where the text is: a path as typed, or `-` for standard input.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The words for a text that couldn't be read.
    pub fn unread(&self, why: impl std::fmt::Display) -> String {
        refused(self.spec, format!("couldn't read the {} from {}: {why}", self.field, self.path))
    }

    /// The command with its text, checked against the socket's limit on a line.
    pub fn filled(mut self, text: &str, sent_as: Option<&str>) -> Result<Value, String> {
        let text = text.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            return Err(refused(self.spec, format!("the {} in {} is empty", self.field, self.path)));
        }
        self.cmd[self.spec.name][self.field] = json!(text);
        // The socket allows MAX_LINE bytes before the terminating newline.
        let size = super::request_line(&self.cmd, sent_as).len();
        if size > MAX_LINE {
            let name = self.spec.name;
            return Err(refused(
                self.spec,
                format!("the {name} request is {size} bytes, over Mork's {MAX_LINE}-byte line"),
            ));
        }
        Ok(self.cmd)
    }
}
