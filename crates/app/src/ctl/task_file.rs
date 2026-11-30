// File options are local to ctl so the engine receives the same text fields as JSON callers.

use std::io::Read;

use mork_types::catalog::{CommandSpec, FieldType, file_input, signature};
use mork_types::protocol::MAX_LINE;
use serde_json::{Value, json};

fn refused(spec: &CommandSpec, why: impl std::fmt::Display) -> String {
    format!("{why}\nusage: {}", signature(spec))
}

/// A command whose text is still to be read, with its other words checked.
pub struct Pending {
    spec: &'static CommandSpec,
    field: &'static str,
    path: String,
    cmd: Value,
}

/// Checks file arguments before handover so only the running build reads the text.
pub fn prepare(spec: &'static CommandSpec, args: &[String]) -> Result<Option<Pending>, String> {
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
        let field = a.strip_prefix("--").and_then(|n| spec.fields.iter().find(|f| f.name == n));
        let width = if field.is_some_and(|f| f.ty != FieldType::Bool) { 2 } else { 1 };
        rest.extend(args.iter().skip(i).take(width).cloned());
        i += width;
    }
    if inline && path.is_some() {
        return Err(both.into());
    }
    Ok(path.map(|p| (p, rest)))
}

impl Pending {
    /// Reads text once, from the file or from stdin for `-`.
    pub fn read(&self) -> Result<String, String> {
        let mut text = String::new();
        let read = if self.path == "-" {
            std::io::stdin().read_to_string(&mut text).map(|_| ())
        } else {
            std::fs::read_to_string(&self.path).map(|t| text = t)
        };
        read.map_err(|e| refused(self.spec, format!("couldn't read the {} from {}: {e}", self.field, self.path)))?;
        Ok(text)
    }

    /// Builds the request line with the file text and checks it against the socket limit.
    pub fn line(mut self, text: &str, sent_as: Option<&str>) -> Result<String, String> {
        let text = text.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            return Err(refused(self.spec, format!("the {} in {} is empty", self.field, self.path)));
        }
        self.cmd[self.spec.name][self.field] = json!(text);
        let line = super::request_line(&self.cmd, sent_as);
        // The socket allows MAX_LINE bytes before the terminating newline.
        if line.len() > MAX_LINE {
            let size = line.len();
            let name = self.spec.name;
            return Err(refused(
                self.spec,
                format!("the {name} request is {size} bytes, over Mork's {MAX_LINE}-byte line"),
            ));
        }
        Ok(line)
    }
}

#[cfg(test)]
mod tests {
    use mork_types::catalog::CATALOG;
    use mork_types::protocol::MAX_LINE;
    use serde_json::{Value, json};

    use super::{Pending, prepare};

    const BOTH: &str = "spawn takes its task in words or from --task-file, not both";

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn pending(line: &str) -> Result<Option<Pending>, String> {
        let spec = CATALOG.iter().find(|c| c.name == "spawn").ok_or("no spawn")?;
        prepare(spec, &words(line))
    }

    #[test]
    fn the_file_text_is_the_task_verbatim_but_its_trailing_newlines() {
        let p = pending("fac-1 researcher --difficulty code=3.5 --task-file task.md").unwrap().unwrap();
        let text = "Read `a` and (b), it's \"quoted\".\n\n";
        let line: Value = serde_json::from_str(&p.line(text, None).unwrap()).unwrap();
        let want = json!({"card": "fac-1", "role": "researcher", "difficulty": "code=3.5",
                          "task": "Read `a` and (b), it's \"quoted\"."});
        assert_eq!(line["cmd"]["spawn"], want);
    }

    #[test]
    fn a_task_in_words_beside_the_file_is_refused() {
        assert!(
            pending("fac-1 researcher --difficulty code=3.5 look here --task-file -")
                .is_err_and(|e| e.starts_with(BOTH))
        );
        assert!(pending("fac-1 researcher --task look --task-file -").is_err_and(|e| e.starts_with(BOTH)));
        assert!(pending("fac-1 researcher --task-file").is_err());
        assert!(pending("fac-1 researcher look here").unwrap().is_none());
        assert!(pending("pr-ex-12 reviewer --topic correctness --task review").unwrap().is_none());
        assert!(pending("fac-1 researcher --task-file - --task look").is_err_and(|e| e.starts_with(BOTH)));
        assert!(
            pending("pr-ex-12 reviewer --difficulty correctness=3.5 --task-file - --topic")
                .is_err_and(|e| e.starts_with("--topic needs a value"))
        );
    }

    #[test]
    fn an_option_value_that_looks_like_an_option_is_kept() {
        let p = pending("pr-ex-12 reviewer --difficulty correctness=3.5 --topic --task-file --task-file -")
            .unwrap()
            .unwrap();
        let line: Value = serde_json::from_str(&p.line("review it", None).unwrap()).unwrap();
        assert_eq!(line["cmd"]["spawn"]["topic"], json!("--task-file"));
        assert_eq!(line["cmd"]["spawn"]["task"], json!("review it"));
    }

    #[test]
    fn an_empty_text_is_refused() {
        let p = pending("fac-1 researcher --difficulty code=3.5 --task-file -").unwrap().unwrap();
        assert!(p.line("\n\n", None).is_err());
    }

    #[test]
    fn a_request_over_the_line_limit_is_refused() {
        let p = pending("fac-1 researcher --difficulty code=3.5 --task-file -").unwrap().unwrap();
        // Each quote takes two bytes once escaped: half the limit in quotes passes it.
        assert!(p.line(&"\"".repeat(MAX_LINE / 2), None).is_err());
        let make = || pending("fac-1 researcher --difficulty code=3.5 --task-file -").unwrap().unwrap();
        let overhead = make().line("a", None).unwrap().len() - 1;
        let at_limit = "a".repeat(MAX_LINE - overhead);
        assert_eq!(make().line(&at_limit, None).unwrap().len(), MAX_LINE);
        assert!(make().line(&(at_limit + "a"), None).is_err());
    }
}
