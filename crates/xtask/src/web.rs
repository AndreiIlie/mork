//! Typechecking, building, and class-rule scanning for `web/`.

use std::path::Path;
use std::process::{Command, Output};
use std::time::SystemTime;

/// A located finding from the web class check or typecheck.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WebFinding {
    pub file: String,
    pub line: u64,
    pub summary: String,
    pub proof: String,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Whether `web/` needs `npm ci`: `node_modules` missing or `package-lock.json` newer than its copy.
pub fn needs_install(web_dir: &Path) -> bool {
    if !web_dir.join("node_modules").is_dir() {
        return true;
    }
    let lock = mtime(&web_dir.join("package-lock.json"));
    let installed = mtime(&web_dir.join("node_modules/.package-lock.json"));
    match (lock, installed) {
        (Some(lock), Some(installed)) => lock > installed,
        _ => true,
    }
}

/// Builds an `npm` command rooted in `web_dir`.
pub fn npm(web_dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("npm");
    c.current_dir(web_dir).args(args);
    c
}

fn capture(web_dir: &Path, args: &[&str]) -> Result<Output, String> {
    npm(web_dir, args).output().map_err(|e| format!("couldn't run npm: {e}"))
}

fn combined(out: &Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    format!("{stdout}\n{stderr}").trim().to_owned()
}

fn class_script(web: &Path, args: &[&str]) -> Result<Output, String> {
    let out = Command::new("node")
        .args(args)
        .current_dir(web)
        .output()
        .map_err(|e| format!("couldn't run web class check: {e}"))?;
    if !out.status.success() {
        return Err(format!("node {} failed ({})\n{}", args.join(" "), out.status, combined(&out)));
    }
    Ok(out)
}

/// Runs the class checker and returns its located findings for the web sources.
pub fn check_classes(web: &Path) -> Result<Vec<WebFinding>, String> {
    let out = class_script(web, &["check-classes.mjs"])?;
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid web class findings: {e}"))
}

/// Runs install (when needed), class-rule checks, typecheck, and build for `xtask checks`.
pub fn check_findings(root: &Path) -> Result<Vec<WebFinding>, String> {
    let web = root.join("web");
    if needs_install(&web) {
        let out = capture(&web, &["ci"])?;
        if !out.status.success() {
            return Err(format!("npm ci failed ({})\n{}", out.status, combined(&out)));
        }
    }
    let mut findings = check_classes(&web)?;
    let tc = capture(&web, &["run", "typecheck"])?;
    let text = combined(&tc);
    let errors = parse_tsc(&text);
    if !tc.status.success() {
        if errors.is_empty() {
            return Err(format!("npm run typecheck failed ({}) without located diagnostics\n{text}", tc.status));
        }
        findings.extend(errors);
        return Ok(findings);
    }
    findings.extend(errors);
    if !findings.is_empty() {
        return Ok(findings);
    }
    let build = capture(&web, &["run", "build"])?;
    if !build.status.success() {
        return Err(format!("npm run build failed ({})\n{}", build.status, combined(&build)));
    }
    Ok(Vec::new())
}

fn parse_header(line: &str) -> Option<(String, u64, String)> {
    let (loc, rest) = line.split_once("): ")?;
    if !rest.starts_with("error TS") {
        return None;
    }
    let (file, coords) = loc.rsplit_once('(')?;
    let (row, col) = coords.split_once(',')?;
    if file.is_empty() || col.is_empty() || !col.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let line_no = row.parse::<u64>().ok()?;
    Some((file.trim().replace('\\', "/"), line_no, rest.trim().to_owned()))
}

/// Parses `file(line,col): error TS…` lines and indented continuation lines from `tsc --noEmit --pretty false`.
pub fn parse_tsc(output: &str) -> Vec<WebFinding> {
    let mut out: Vec<WebFinding> = Vec::new();
    for line in output.lines() {
        if let Some((file, line_no, summary)) = parse_header(line) {
            out.push(WebFinding { file, line: line_no, summary, proof: line.to_owned() });
        } else if line.starts_with("  ")
            && let Some(last) = out.last_mut()
        {
            last.proof.push('\n');
            last.proof.push_str(line);
        }
    }
    out
}
