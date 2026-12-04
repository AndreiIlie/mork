//! Testing, typechecking, building, and class-rule scanning for `web/`.

use std::path::Path;
use std::process::{Command, Output};
use std::time::SystemTime;

/// A located finding from the web tests, class check, or typecheck.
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

/// Tests the class checker and returns its located findings for the web sources.
pub fn check_classes(web: &Path) -> Result<Vec<WebFinding>, String> {
    class_script(web, &["--test", "check-classes.test.mjs"])?;
    let out = class_script(web, &["check-classes.mjs"])?;
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid web class findings: {e}"))
}

/// Runs install (when needed), tests, class-rule checks, typecheck, and build for `xtask checks`.
pub fn check_findings(root: &Path) -> Result<Vec<WebFinding>, String> {
    let web = root.join("web");
    if needs_install(&web) {
        let out = capture(&web, &["ci"])?;
        if !out.status.success() {
            return Err(format!("npm ci failed ({})\n{}", out.status, combined(&out)));
        }
    }
    let mut findings = check_tests(&web)?;
    findings.extend(check_classes(&web)?);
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

fn check_tests(web: &Path) -> Result<Vec<WebFinding>, String> {
    let out =
        npm(web, &["test"]).env("FORCE_COLOR", "0").output().map_err(|e| format!("couldn't run npm test: {e}"))?;
    if out.status.success() {
        return Ok(Vec::new());
    }
    let findings = parse_test_failures(&String::from_utf8_lossy(&out.stdout));
    if findings.is_empty() {
        return Err(format!("npm test failed ({})\n{}", out.status, combined(&out)));
    }
    Ok(findings)
}

fn parse_test_failures(output: &str) -> Vec<WebFinding> {
    let Some((_, summary)) = output.split_once("\n✖ failing tests:") else {
        return Vec::new();
    };
    summary.split("\ntest at ").skip(1).filter_map(parse_test_failure).collect()
}

fn parse_test_failure(failure: &str) -> Option<WebFinding> {
    let (location, detail) = failure.split_once('\n')?;
    let (file_and_line, column) = location.rsplit_once(':')?;
    let (file, line) = file_and_line.rsplit_once(':')?;
    let line = line.parse().ok()?;
    column.parse::<u64>().ok()?;
    let summary = detail.lines().next()?.strip_prefix("✖ ")?;
    if file.is_empty() || line == 0 {
        return None;
    }
    Some(WebFinding {
        file: file.replace('\\', "/"),
        line,
        summary: format!("Web test failed: {summary}"),
        proof: format!("test at {}", failure.trim_end()),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_node_test_failures_with_their_own_location_and_proof() {
        let output = "\
✖ resolves a label (1ms)
✖ collapses a branch (2ms)
ℹ fail 2

✖ failing tests:

test at src/Labels.test.mjs:4:1
✖ resolves a label (1ms)
  AssertionError: expected a label

test at src/Branch view.test.mjs:17:3
✖ collapses a branch (2ms)
  Error: expected a collapsed branch
";
        let got = parse_test_failures(output);
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0],
            WebFinding {
                file: "src/Labels.test.mjs".into(),
                line: 4,
                summary: "Web test failed: resolves a label (1ms)".into(),
                proof: "test at src/Labels.test.mjs:4:1\n✖ resolves a label (1ms)\n  AssertionError: expected a label"
                    .into(),
            },
        );
        assert_eq!(got[1].file, "src/Branch view.test.mjs");
        assert_eq!(got[1].line, 17);
        assert!(got[1].proof.ends_with("Error: expected a collapsed branch"));
    }

    #[test]
    fn ignores_node_errors_without_a_usable_test_location() {
        assert!(parse_test_failures("> node --test\nnode: bad option\n").is_empty());
        assert!(parse_test_failures("\n✖ failing tests:\n\n✖ failed to start worker\n").is_empty());
        assert!(parse_test_failures("\n✖ failing tests:\n\ntest at src/Test.test.mjs:0:1\n✖ failed\n").is_empty());
    }

    #[test]
    fn parses_tsc_single_and_multiline_errors_and_ignores_npm_banner() {
        let output = "\
> mork-web@ typecheck
> tsc --noEmit --pretty false

src/App.tsx(12,5): error TS2322: Type 'number' is not assignable to type 'string'.
  Type 'number' is not assignable to type 'string'.
src/bridge.ts(40,10): error TS2304: Cannot find name 'foo'.
";
        let got = parse_tsc(output);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].file, "src/App.tsx");
        assert_eq!(got[0].line, 12);
        assert_eq!(got[0].summary, "error TS2322: Type 'number' is not assignable to type 'string'.");
        assert_eq!(
            got[0].proof,
            "src/App.tsx(12,5): error TS2322: Type 'number' is not assignable to type 'string'.\n  Type 'number' is not assignable to type 'string'."
        );
        assert_eq!(got[1].file, "src/bridge.ts");
        assert_eq!(got[1].line, 40);
        assert_eq!(got[1].summary, "error TS2304: Cannot find name 'foo'.");
    }

    #[test]
    fn ignores_unlocated_tsc_errors() {
        let output = "error TS5023: Unknown compiler option '--bogus'.\n";
        assert!(parse_tsc(output).is_empty());
    }
}
