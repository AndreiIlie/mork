mod diagnostics;
mod doc_paths;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

enum Mode {
    Plain,
    Report { base: String, path: PathBuf },
}

struct Report {
    components: Vec<Value>,
    findings: Vec<Value>,
    errors: Vec<(&'static str, String)>,
    steps: Vec<(&'static str, bool)>,
    status: u8,
}

impl Report {
    fn step(&mut self, name: &'static str, result: Result<Vec<Value>, String>, plain: bool) {
        let status = match result {
            Ok(found) => {
                let status = u8::from(!found.is_empty());
                self.findings.extend(found);
                status
            }
            Err(e) => {
                if plain {
                    self.errors.push((name, e));
                } else {
                    eprintln!("xtask: {name}: untrusted: {e}");
                }
                2
            }
        };
        self.status = self.status.max(status);
        self.steps.push((name, status == 0));
        self.components.push(json!({"name": name, "status": status}));
        let label = if plain { ["ok", "FAILED", "FAILED"] } else { ["ok", "FAILED", "untrusted"] };
        eprintln!("xtask: {name}: {}", label[usize::from(status)]);
    }
}

fn arguments() -> Result<Mode, String> {
    let mut args = std::env::args().skip(2).peekable();
    if args.peek().is_none() {
        return Ok(Mode::Plain);
    }
    let (mut base, mut path) = (None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" if base.is_none() => base = Some(args.next().ok_or("--base needs a value")?),
            "--json" if path.is_none() => path = Some(PathBuf::from(args.next().ok_or("--json needs a value")?)),
            _ => return Err(format!("unknown or repeated argument: {arg}")),
        }
    }
    Ok(Mode::Report { base: base.ok_or("--base is required")?, path: path.ok_or("--json is required")? })
}

fn output(mut command: Command) -> Result<std::process::Output, String> {
    command
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .map_err(|e| format!("couldn't run {}: {e}", command.get_program().display()))
}

fn child(tool: &str, command: Command) -> Result<Vec<Value>, String> {
    let out = output(command)?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let found = if tool == "rustfmt" {
        diagnostics::rustfmt(&xtask::root(), &format!("{stdout}\n{stderr}"))?
    } else {
        diagnostics::clippy(&xtask::root(), &stdout)?
    };
    let code = out.status.code();
    let expected = if tool == "rustfmt" { 1 } else { 101 };
    if !out.status.success() && (code != Some(expected) || found.is_empty()) {
        return Err(format!("{} without a complete located diagnosis\n{stdout}\n{stderr}", out.status));
    }
    Ok(found)
}

fn problems(root: &Path, texts: Vec<String>, tool: &str) -> Result<Vec<Value>, String> {
    texts.iter().map(|text| diagnostics::problem(root, text, tool)).collect()
}

fn web(root: &Path) -> Result<Vec<Value>, String> {
    xtask::web::check_findings(root)?
        .into_iter()
        .map(|e| {
            let file = format!("web/{}", e.file.trim_start_matches("./"));
            diagnostics::finding_eof(root, &file, e.line, &e.summary, &e.proof, "web")
        })
        .collect()
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.current_dir(root).args(args);
    let out = output(command)?;
    if !out.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr)));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("git {}: {e}", args.join(" ")))
}

fn collect(root: &Path, plain: bool) -> (Report, Result<String, String>) {
    let mut report =
        Report { components: Vec::new(), findings: Vec::new(), errors: Vec::new(), steps: Vec::new(), status: 0 };
    let head = git(root, &["rev-parse", "HEAD"]).map(|sha| sha.trim().to_owned());
    report.step(
        doc_paths::NAME,
        head.as_deref().map_err(Clone::clone).and_then(|sha| doc_paths::check(root, sha)),
        plain,
    );
    report.step(
        "web types",
        problems(root, xtask::web_types::check(root).err().into_iter().collect(), "web types"),
        plain,
    );
    report.step("rustfmt", child("rustfmt", super::rustfmt()), plain);
    report.step("comments", problems(root, xtask::comments::check(root), "comments"), plain);
    report.step("clippy", child("clippy", super::clippy(true)), plain);
    report.step("audits", problems(root, super::audits(), "audits"), plain);
    report.step("web", web(root), plain);
    (report, head)
}

fn print_plain(report: &Report) -> u8 {
    for finding in &report.findings {
        let file = finding["file"].as_str().unwrap_or_default();
        let line = finding["line"].as_u64().unwrap_or(0);
        let tool = finding["tool"].as_str().unwrap_or_default();
        let summary = finding["summary"].as_str().unwrap_or_default();
        eprintln!("{file}:{line}: [{tool}] {summary}");
        let proof = finding["proof"].as_str().unwrap_or_default();
        if !(proof.lines().count() == 1 && proof.ends_with(summary)) {
            for text in proof.lines() {
                eprintln!("  {text}");
            }
        }
    }
    for (name, error) in &report.errors {
        eprintln!("xtask: {name}: {error}");
    }
    u8::from(!super::verdict("checks", &report.steps))
}

pub(super) fn run() -> u8 {
    let mode = match arguments() {
        Ok(mode) => mode,
        Err(e) => {
            eprintln!("xtask checks: {e}");
            return 2;
        }
    };
    let root = xtask::root();
    let (report, head) = collect(&root, matches!(mode, Mode::Plain));
    let Mode::Report { base, path } = mode else {
        return print_plain(&report);
    };
    let document = json!({"status": report.status, "components": report.components,
        "findings": report.findings, "base": base, "head": head.ok()});
    if let Err(e) = write(&path, &document) {
        eprintln!("xtask checks: couldn't write {}: {e}", path.display());
        return 2;
    }
    eprintln!("xtask: checks: status {}, {} findings", report.status, report.findings.len());
    report.status
}

fn write(path: &Path, document: &Value) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(document).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}
