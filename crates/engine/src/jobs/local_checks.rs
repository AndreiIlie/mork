//! `mork test --checks` (fac-165, fac-261): the gate's checks on the clone as it stands, from its
//! branch point, uncommitted changes and new files included; nothing kept.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::slot_client::{Link, Purpose, fail, io_dir, lease, run_leased};
use super::test_log::{self, Log};
use crate::runtime::locate::locate;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CheckCompletion {
    pub root: PathBuf,
    pub report: PathBuf,
    pub hidden: bool,
    /// The project's `infra_exits`, for a plain command, judged by its exit alone; none for one that writes a report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<Vec<u8>>,
}

pub(super) enum CheckLog<'a> {
    Open(Log),
    Resumed(&'a Path),
}

impl CheckLog<'_> {
    fn tell(self, trusted: bool) {
        if trusted {
            let path = match &self {
                Self::Open(log) => log.path(),
                Self::Resumed(path) => path,
            };
            println!("checks: the full log: {}", path.display());
        } else {
            match self {
                Self::Open(log) => log.tell(false),
                Self::Resumed(path) => test_log::tell_path(path, false),
            }
        }
    }
}

/// `mork test --checks [paths…]`; its exit code. Paths are accepted and ignored: the gate checks
/// the whole diff from the branch point. The checks' own output is kept in a log unless `full`.
pub(super) fn run(mut link: Link, args: &[String], paths: &[String], own: &str, full: bool) -> i32 {
    let root = match git(None, &["rev-parse", "--show-toplevel"]) {
        Ok(r) => PathBuf::from(r),
        Err(e) => return fail(&format!("no clone here: {e}"), 2),
    };
    // The checks read the working tree, so they see what isn't committed yet; the gate sees `built`'s head.
    let dirty = match git(Some(&root), &["status", "--porcelain=v1", "--untracked-files=all"]) {
        Ok(s) => !s.is_empty(),
        Err(e) => return fail(&e, 2),
    };
    let answer = match lease(&mut link, args, own, "checks", paths) {
        Ok(v) => v,
        Err(code) => return code,
    };
    let base = answer["base"].as_str().unwrap_or_default();
    let fork = merge_base(&root, base, answer["fork"].as_str());
    let head = match git(Some(&root), &["rev-parse", "HEAD"]) {
        Ok(h) => h,
        Err(e) => return fail(&e, 2),
    };
    let checks = &answer["checks"];
    let plain = checks["plain"] == true;
    let extra = if dirty { ", with the uncommitted changes and new files" } else { "" };
    let fork = match fork {
        Ok(f) => {
            println!("mork test --checks: whole committed diff, {f}..{head}{extra}");
            Some(f)
        }
        // A plain command is given no base, so only the scan of the commit messages goes without one.
        Err(e) if plain => {
            println!("mork test --checks: {head}{extra}; the commit messages aren't scanned: {e}");
            None
        }
        Err(e) => return fail(&e, 2),
    };
    if !paths.is_empty() {
        println!("  the paths given are ignored: {}", paths.join(" "));
    }
    let fork = fork.as_deref();
    match checks["command"].as_str() {
        Some(command) if plain => println!("  checks, from {}: {command}", root.display()),
        Some(command) => {
            let at = &checks["at"];
            let state = if at["dirty"].as_bool() == Some(true) { "with uncommitted changes" } else { "clean" };
            let commit = at["commit"].as_str().filter(|c| !c.is_empty()).unwrap_or("unknown");
            println!("  checks: {command} --base {}, from {}", fork.unwrap_or_default(), root.display());
            println!("    the checks folder {} at {commit}, {state}", checks["folder"].as_str().unwrap_or_default());
        }
        None => println!("  {}", answer["no_checks"].as_str().unwrap_or("No separate checks command is configured.")),
    }
    let hidden = fork.is_some_and(|fork| hide_scan(&root, fork, &answer["internals"]));
    match answer["lease"]["id"].as_str() {
        Some(lease) => checks_stage(link, lease, &answer, (&root, fork.unwrap_or_default()), own, full, hidden),
        None => i32::from(hidden),
    }
}

// The submission's hide-list check on the committed messages from the fork, every match with its commits
// (fac-852); whether it found any. Only the hide list the engine sent is applied: a path in Mork's home never is.
fn hide_scan(root: &Path, fork: &str, internals: &Value) -> bool {
    let Ok(cfg) = serde_json::from_value::<mork_types::config::Internals>(internals.clone()) else { return false };
    let range = format!("{fork}..HEAD");
    let Ok(log) = git(Some(root), &["log", "--format=%x00%h%n%B", &range]) else { return false };
    let commits = mork_core::internals::split_log(&log);
    match mork_core::internals::in_commits(&cfg, "", &commits) {
        Some(found) => {
            println!(
                "hide list: the commit messages hold {found}. Reword them before `built`: the submission refuses them."
            );
            true
        }
        None => false,
    }
}

const PLAIN_STATUS: &str = "checks-status.json";

#[derive(Debug, Serialize, Deserialize)]
struct PlainStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Runs a plain checks command inside the slot guard and writes its raw exit code or signal for `finish`.
pub(super) fn plain_status(args: &[String]) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    let [path, sep, program, rest @ ..] = args else {
        return fail("mork test --plain-status <file> -- <program> [args...]", 2);
    };
    if sep != "--" {
        return fail("mork test --plain-status <file> -- <program> [args...]", 2);
    }
    let (record, code) = match Command::new(program).args(rest).status() {
        Ok(status) => {
            let (code, signal) = (status.code(), status.signal());
            let exit = code.or_else(|| signal.map(|s| 128 + s)).unwrap_or(1);
            (PlainStatus { code, signal, error: None }, exit)
        }
        Err(e) => {
            eprintln!("mork test: {program}: {e}");
            (PlainStatus { code: None, signal: None, error: Some(e.to_string()) }, 127)
        }
    };
    if let Ok(text) = serde_json::to_string(&record) {
        let _ = std::fs::write(path, text);
    }
    code
}

// The gate never runs a checks folder with uncommitted changes (4.7.2): neither does this.
fn checks_stage(
    mut link: Link,
    lease: &str,
    answer: &Value,
    (root, fork): (&Path, &str),
    own: &str,
    full: bool,
    hidden: bool,
) -> i32 {
    if answer["checks"]["at"]["dirty"].as_bool() == Some(true) {
        let _ = link.ask(json!({"test.done": {"lease": lease, "exit": 2}}));
        println!("checks: not run: the checks folder has uncommitted changes, and the gate runs none then");
        return 2;
    }
    let io = io_dir();
    let checks = &answer["checks"];
    let plain =
        (checks["plain"] == true).then(|| serde_json::from_value(checks["infra_exits"].clone()).unwrap_or_default());
    // A plain command runs as written, whatever it holds.
    let filled = |s: &str| if plain.is_some() { s.to_owned() } else { s.replace("{io}", &io).replace("{fork}", fork) };
    let argv: Vec<String> = answer["lease"]["argv"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(filled).collect())
        .unwrap_or_default();
    let (report, run_argv) = plain_argv(&io, plain.is_some(), argv);
    let checks = CheckCompletion { root: root.to_owned(), report, hidden, plain };
    let _ = std::fs::remove_file(&checks.report);
    let log = if full { None } else { Log::open("checks") };
    match run_leased(link, lease, &run_argv, Some(root), own, log.as_ref(), Purpose::Checks(&checks)) {
        Ok(end) => finish(&checks, end.code(), log.map(CheckLog::Open)),
        Err(code) => {
            let _ = std::fs::remove_file(&checks.report);
            if let Some(log) = log {
                log.tell(false);
            }
            code
        }
    }
}

fn plain_argv(io: &str, is_plain: bool, argv: Vec<String>) -> (PathBuf, Vec<String>) {
    if is_plain
        && !io.is_empty()
        && !argv.is_empty()
        && let Ok(exe) = std::env::current_exe()
    {
        let status = Path::new(io).join(PLAIN_STATUS);
        let mut wrapped = vec![
            exe.display().to_string(),
            "test".into(),
            "--plain-status".into(),
            status.display().to_string(),
            "--".into(),
        ];
        wrapped.extend(argv);
        return (status, wrapped);
    }
    (Path::new(io).join("checks.json"), argv)
}

pub(super) fn finish(checks: &CheckCompletion, code: i32, log: Option<CheckLog<'_>>) -> i32 {
    if let Some(infra_exits) = &checks.plain {
        return finish_plain(checks, code, infra_exits, log);
    }
    println!("checks: exit {code}");
    let report = std::fs::read_to_string(&checks.report).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    // The seat's folder outlives the turn (fac-654): no later run reads this one's report.
    let _ = std::fs::remove_file(&checks.report);
    let findings = report.as_ref().and_then(|r| r["findings"].as_array()).cloned().unwrap_or_default();
    let located: Vec<_> = findings
        .iter()
        .map(|f| locate(&checks.root, f["file"].as_str().unwrap_or_default(), f["line"].as_i64().unwrap_or(0)))
        .collect();
    // The gate's own judgement of the run (4.7.5); the folder's state was judged before it.
    let verdict = mork_core::lifecycle::gates::report_verdict(Some(code), report.as_ref(), &located);
    // An untrusted run's reason is in its output; a trusted one's findings say what it found.
    if let Some(log) = log {
        log.tell(verdict.is_ok());
    }
    match verdict {
        Err(why) => fail(&format!("checks: the gate wouldn't trust this run: {why}"), 2),
        Ok(0) => i32::from(checks.hidden),
        Ok(n) => {
            println!("checks: {n} finding(s)");
            print_findings(&findings);
            1
        }
    }
}

// A plain command's exit or direct signal is its whole result, sorted as the gate sorts it.
fn finish_plain(checks: &CheckCompletion, code: i32, infra_exits: &[u8], log: Option<CheckLog<'_>>) -> i32 {
    let expects_status = checks.report.file_name().is_some_and(|n| n == PLAIN_STATUS);
    let recorded =
        std::fs::read_to_string(&checks.report).ok().and_then(|t| serde_json::from_str::<PlainStatus>(&t).ok());
    let _ = std::fs::remove_file(&checks.report);
    let status = match recorded {
        Some(s) => s,
        // A handover from an older build wrote no status file; if ours did not write one, it was killed before ending.
        None if expects_status => PlainStatus { code: None, signal: None, error: None },
        None => PlainStatus { code: Some(code), signal: None, error: None },
    };
    let passed = status.code == Some(0) && status.signal.is_none() && status.error.is_none();
    match (status.code, status.signal, status.error.as_deref()) {
        (Some(exit), None, None) => println!("checks: exit {exit}"),
        (None, Some(sig), None) => println!("checks: signal {sig}"),
        (_, _, Some(err)) => println!("checks: launch failed: {err}"),
        _ => println!("checks: exit {code}"),
    }
    if let Some(log) = log {
        log.tell(passed);
    }
    if passed {
        return i32::from(checks.hidden);
    }
    match (status.code, status.signal, status.error.as_deref()) {
        (None, Some(sig), _) => fail(&format!("checks: the gate would hold signal {sig} as no result for the code"), 2),
        (_, _, Some(_)) => fail("checks: the gate would hold this launch failure as no result for the code", 2),
        (Some(exit), None, None) if mork_core::queue::run_faults::no_result(exit, infra_exits) => {
            fail(&format!("checks: the gate would hold exit {exit} as no result for the code"), 2)
        }
        (Some(_), None, None) => {
            println!("checks: failed");
            1
        }
        _ => fail(&format!("checks: the gate would hold exit {code} as no result for the code"), 2),
    }
}

fn print_findings(findings: &[Value]) {
    for f in findings {
        println!(
            "  {}:{}: {}",
            f["file"].as_str().unwrap_or_default(),
            f["line"],
            f["summary"].as_str().unwrap_or_default()
        );
        if let Some(fix) = f["fix"].as_str() {
            println!("    fix: {fix}");
        }
        let summary = f["summary"].as_str().unwrap_or_default();
        let proof = f["proof"].as_str().unwrap_or_default();
        // An audit's or comment's proof is its own heading line again: printing it says the finding twice.
        if proof.lines().count() == 1 && proof.ends_with(summary) {
            continue;
        }
        for line in proof.lines() {
            println!("    {line}");
        }
    }
}

// The gate's base: the branch point with the project's base as this clone last fetched it. A clone
// with no `origin/<base>` (a review round's) has the fork Mork gave it.
fn merge_base(root: &Path, base: &str, fork: Option<&str>) -> Result<String, String> {
    if base.is_empty() {
        return Err("Mork named no base branch".into());
    }
    let tracked = format!("refs/remotes/origin/{base}");
    if git(Some(root), &["rev-parse", "--verify", "-q", &tracked]).is_err() {
        return fork
            .map(str::to_owned)
            .ok_or_else(|| format!("no origin/{base} in this clone, and no fork to check from"));
    }
    git(Some(root), &["merge-base", "HEAD", &tracked]).map_err(|e| format!("no branch point with origin/{base}: {e}"))
}

fn git(dir: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.arg("-C").arg(d);
    }
    let out = cmd.args(args).output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
