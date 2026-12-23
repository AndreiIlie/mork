// 1.12.8, 1.10.8
#![forbid(unsafe_code)]

mod checks;

use std::process::{Command, ExitCode};

fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(xtask::root());
    c
}

// A step that fails says why, even when its child said nothing or never started (fac-141).
fn run(mut c: Command, what: &str) -> bool {
    eprintln!("xtask: {what}");
    let cause = match c.status() {
        Ok(s) if s.success() => return true,
        Ok(s) => s.to_string(),
        Err(e) => format!("couldn't run {}: {e}", c.get_program().display()),
    };
    eprintln!("xtask: {what}: FAILED, {cause}");
    false
}

// The last line names every step's verdict: the train keeps only the output's tail (fac-141).
fn verdict(task: &str, steps: &[(&str, bool)]) -> bool {
    let said: Vec<String> = steps.iter().map(|(s, ok)| format!("{s} {}", if *ok { "ok" } else { "FAILED" })).collect();
    eprintln!("xtask: {task}: {}", said.join(", "));
    steps.iter().all(|(_, ok)| *ok)
}

fn audits() -> Vec<String> {
    let root = xtask::root();
    let mut problems = Vec::new();
    match xtask::graph::metadata(&root) {
        Ok(meta) => {
            problems.extend(xtask::graph::check_graph(&meta));
            problems.extend(xtask::graph::check_forbid(&meta, &root));
        }
        Err(e) => problems.push(e),
    }
    problems.extend(xtask::source::check(&root));
    problems.extend(xtask::caps::check(&root));
    problems.extend(xtask::sentences::check(&root));
    problems
}

fn report(problems: &[String]) -> bool {
    for p in problems {
        eprintln!("  {p}");
    }
    problems.is_empty()
}

fn comments() -> bool {
    eprintln!("xtask: comments");
    report(&xtask::comments::check(&xtask::root()))
}

fn web_classes(web: &std::path::Path) -> bool {
    eprintln!("xtask: web classes");
    let found = match xtask::web::check_classes(web) {
        Ok(found) => found,
        Err(e) => return report(&[e]),
    };
    let lines: Vec<String> = found.iter().map(|e| format!("web/{}:{}: {}", e.file, e.line, e.summary)).collect();
    report(&lines)
}

fn web() -> bool {
    let dir = xtask::root().join("web");
    if xtask::web::needs_install(&dir) && !run(xtask::web::npm(&dir, &["ci"]), "web install") {
        return false;
    }
    web_classes(&dir)
        && run(xtask::web::npm(&dir, &["run", "typecheck"]), "web typecheck")
        && run(xtask::web::npm(&dir, &["run", "build"]), "web build")
}

fn rustfmt() -> Command {
    let mut fmt = cargo();
    fmt.args(["fmt", "--all", "--check"]);
    fmt
}

const CLIPPY_PASSES: [(&str, &[&str]); 2] =
    [("clippy", &["--workspace", "--all-features"]), ("production clippy", &["--workspace"])];

fn clippy(targets: &[&str], json: bool) -> Command {
    let mut cmd = cargo();
    cmd.arg("clippy").args(targets);
    if json {
        cmd.arg("--message-format=json");
    }
    cmd.args(["--", "-D", "warnings"]);
    cmd
}

fn check() -> bool {
    let wire_ok = report(&xtask::web_types::check(&xtask::root()).err().into_iter().collect::<Vec<_>>());
    let fmt_ok = run(rustfmt(), "rustfmt");
    let comments_ok = comments();
    let mut steps = vec![("web types", wire_ok), ("rustfmt", fmt_ok), ("comments", comments_ok)];
    // Clippy has no lint for a comment's length: the comment rules fail the check before it runs (fac-2).
    if !comments_ok {
        return verdict("check", &steps);
    }
    for (name, targets) in CLIPPY_PASSES {
        steps.push((name, run(clippy(targets, false), name)));
    }
    eprintln!("xtask: audits");
    steps.push(("audits", report(&audits())));
    steps.push(("web", web()));
    verdict("check", &steps)
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("checks") {
        return ExitCode::from(checks::run());
    }
    let ok = match std::env::args().nth(1).as_deref() {
        Some("check") => check(),
        Some("web") => web(),
        Some("web-types") => report(&xtask::web_types::write(&xtask::root()).err().into_iter().collect::<Vec<_>>()),
        Some("audit") => {
            let a = comments();
            eprintln!("xtask: audits");
            let b = report(&audits());
            verdict("audit", &[("comments", a), ("audits", b)])
        }
        _ => {
            eprintln!("usage: cargo xtask <check|checks --base <b> --json <report>|web|web-types|audit>");
            false
        }
    };
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
