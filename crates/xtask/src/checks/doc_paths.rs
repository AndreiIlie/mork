use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use super::{diagnostics, git};

pub(super) const NAME: &str = "doc paths";

// A record of past findings: it cites files as they were then, some deleted since.
const HISTORY: &str = "docs/review-evidence.md";

pub(super) fn check(root: &Path, head: &str) -> Result<Vec<Value>, String> {
    let tree = git(root, &["ls-tree", "-rtz", head])?;
    let entries = tree
        .split_terminator('\0')
        .map(|entry| entry.split_once('\t').map(|(meta, path)| (path, meta)).ok_or("invalid git ls-tree entry"))
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut findings = Vec::new();
    for (&file, &meta) in &entries {
        if !is_markdown(file, meta) {
            continue;
        }
        let source = git(root, &["cat-file", "blob", &format!("{head}:{file}")])?;
        for (index, line) in source.lines().enumerate() {
            let missing: BTreeSet<_> =
                line.split(separator).filter_map(citation).filter(|p| !entries.contains_key(p)).collect();
            for path in missing {
                let summary = format!("cited repository path `{path}` is missing at HEAD");
                findings.push(diagnostics::located(Path::new(file), index as u64 + 1, &summary, line.trim(), NAME));
            }
        }
    }
    Ok(findings)
}

fn is_markdown(file: &str, meta: &str) -> bool {
    meta.starts_with("100")
        && file.ends_with(".md")
        && file != HISTORY
        && (matches!(file, "AGENTS.md" | "SECURITY.md" | "README.md")
            || matches!(file.split_once('/'), Some(("manuals" | "roles" | "skills" | "docs", _))))
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '“' | '”' | '‘' | '’' | '(' | ')' | ',' | ';' | '|')
}

fn citation(token: &str) -> Option<&str> {
    let wrapped = token.trim_end_matches(['.', '!', '?', '…']);
    let token = [("[", "]"), ("<", ">"), ("**", "**"), ("*", "*")]
        .into_iter()
        .find_map(|(open, close)| wrapped.strip_prefix(open)?.strip_suffix(close))
        .unwrap_or(token);
    let token = token.strip_prefix("./").unwrap_or(token);
    let path = token.split([':', '#']).next()?;
    let (dir, _) = path.split_once('/')?;
    if !matches!(dir, "crates" | "web" | "skills" | "manuals" | "roles" | "docs" | "orchestrator-skills" | ".github") {
        return None;
    }
    if path.split('/').any(|part| matches!(part.trim_end_matches(['!', '?']), ".." | "..." | "…")) {
        return None;
    }
    let path = path.trim_end_matches(['.', '!', '?', '/', '…']);
    if path.contains(['<', '>', '*', '?', '[', ']', '{', '}', '$']) {
        return None;
    }
    if matches!(path.strip_prefix("web/").and_then(|s| s.split('/').next()), Some("dist" | "node_modules")) {
        return None;
    }
    Some(path)
}
