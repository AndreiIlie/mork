//! plat apply in a merge train's candidate (fac-945): on an in-repo plat map, the card's stamped plan, its end commits
//! pinned, is folded into the map as one more commit of the candidate, inside the candidate's wall.

use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};

use mork_types::Sha;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::door_ssh::quoted;
use super::work::{NO_HOOKS, WorkError, git_no_hooks, io_err};

/// What a candidate's apply needs: the plan's id, each deliverable's end commit in order, and the card's sealed plat
/// state, copied for plat to read so the sealed approvals outlive every candidate's apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatPart {
    pub card: String,
    pub ends: Vec<Sha>,
    pub state: String,
}

const GUARD: &str = r#"guard() {
  [ "$(git rev-parse --show-toplevel)" = "$(pwd -P)" ] ||
    { echo "the clone's git config moves its work tree off $(pwd -P), so plat isn't run" >&2; exit 3; }
  if [ -n "$1" ]; then s=$(git config --local --get plat.store) && [ "$s" = "$1" ]
  else git config --local --get plat.store > /dev/null; [ $? = 1 ]; fi ||
    { echo "the clone's git config sets a plat.store other than the one Mork set, so plat isn't run" >&2; exit 3; }
}
"#;

/// Builds a plat job script whose Git subprocesses inherit the engine's hook and fsmonitor settings.
/// The body calls `guard <store>` to verify the work tree and local store before invoking plat.
pub fn guarded(body: &str) -> String {
    let settings = NO_HOOKS.as_chunks::<2>().0.iter().filter_map(|[_, setting]| setting.split_once('='));
    let mut exports = String::new();
    let mut count = 0;
    for (key, value) in settings {
        let (key, value) = (quoted(key), quoted(value));
        exports.push_str(&format!("export GIT_CONFIG_KEY_{count}={key} GIT_CONFIG_VALUE_{count}={value}\n"));
        count += 1;
    }
    format!("{exports}export GIT_CONFIG_COUNT={count}\n{GUARD}{body}")
}

// plat's own words go to its stdout file; a copy it can forget approvals in stands in for the sealed state.
const APPLY: &str = r#"state="$1" io="$2" card="$3" main="$4"
guard "" && rm -rf "$io/state" && cp -R "$state" "$io/state" &&
XDG_STATE_HOME="$io/state" plat apply "$card" --main "$main" > "$io/apply.out""#;

/// Deliverable i's end_commit pinned to `ends[i]` and every start_commit dropped, as it isn't in plat's fingerprint and
/// would narrow a range; None for a plan that isn't one or has fewer deliverables than `ends`.
pub fn pin(text: &str, ends: &[Sha]) -> Option<String> {
    let mut plan: Value = serde_json::from_str(text).ok()?;
    let deliverables = plan.get_mut("deliverables")?.as_array_mut()?;
    if deliverables.len() < ends.len() {
        return None;
    }
    for (i, d) in deliverables.iter_mut().enumerate() {
        let d = d.as_object_mut()?;
        d.remove("start_commit");
        if let Some(end) = ends.get(i) {
            d.insert("end_commit".into(), json!(end));
        }
    }
    serde_json::to_string_pretty(&plan).ok()
}

/// The lines of plat apply's output that block it, when it refused: none when it printed no refusal.
pub fn refusal(out: &str) -> Option<Vec<String>> {
    let blocks = |l: &&str| l.contains(": hard: ") || l.ends_with(": not approved") || l.contains(": not applied: ");
    out.lines().any(|l| l.contains(": not applied: ")).then(|| out.lines().filter(blocks).map(str::to_owned).collect())
}

/// Applies the card's plan in the candidate at `dir`, on its branch, and commits the map: plat's blocking lines when it
/// refused, none when it applied or an earlier candidate this one is made on already did. Any other end of plat fails.
pub fn apply(dir: &Path, io: &Path, part: &PlatPart, branch: &str) -> Result<Vec<String>, WorkError> {
    let rel = Path::new(".plat/plans").join(format!("{}.json", part.card));
    let text = match crate::files::read_to_string_beneath(dir, &rel) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        other => other.ok(),
    };
    let Some(pinned) = text.as_deref().and_then(|t| pin(t, &part.ends)) else {
        let n = part.ends.len();
        return Ok(vec![format!(
            "Mork couldn't pin {n} deliverables of the plan at {}: it isn't a regular file or a plan, or holds fewer",
            rel.display()
        )]);
    };
    mork_sys::write_beneath(dir, &rel, pinned.as_bytes()).map_err(io_err(rel.display().to_string()))?;
    let out = Command::new("sh")
        .args(["-c", &guarded(APPLY), "sh", &part.state, &io.display().to_string(), &part.card, branch])
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(io_err("plat apply"))?;
    let said = crate::files::read_to_string_beneath(io, Path::new("apply.out")).unwrap_or_default();
    let code = out.status.code();
    if code == Some(0) {
        git_no_hooks(dir, &["add", "-A", "--", ".plat"])?;
        let message = format!("Apply the plat plan {} to the map", part.card);
        git_no_hooks(dir, &["commit", "-q", "-m", &message])?;
        return Ok(Vec::new());
    }
    match refusal(&said).filter(|_| code == Some(1)) {
        Some(lines) => Ok(lines),
        None => {
            let exit = code.map_or("a signal".to_owned(), |c| format!("exit {c}"));
            let words = String::from_utf8_lossy(&out.stderr);
            Err(WorkError::Order(format!("plat apply couldn't run ({exit}): {}", words.trim())))
        }
    }
}

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_pin_sets_each_end_commit_and_drops_every_start_commit() {
        let (d1, d2) = (Sha::new("1".repeat(40)), Sha::new("2".repeat(40)));
        let stamped = json!({"title": "t", "deliverables": [
            {"changes": [], "base_commit": "b1", "start_commit": "s1"},
            {"changes": [], "base_commit": "b2", "start_commit": "s2", "end_commit": "e2"}
        ]});
        let pinned: Value =
            serde_json::from_str(&pin(&stamped.to_string(), &[d1.clone(), d2.clone()]).unwrap()).unwrap();
        assert_eq!(
            pinned["deliverables"],
            json!([
                {"changes": [], "base_commit": "b1", "end_commit": d1},
                {"changes": [], "base_commit": "b2", "end_commit": d2}
            ])
        );
        assert_eq!(pin(&stamped.to_string(), &[d1.clone(), d2, d1.clone()]), None, "a plan short of the card's");
        assert_eq!(pin("not json", std::slice::from_ref(&d1)), None);
    }

    #[test]
    fn a_refusal_keeps_its_blocking_lines_and_an_error_is_none() {
        let out = "plan \"c\" D1: hard: box \"a\" route GET /x is missing\nplan \"c\" D1: soft: file renamed\n\
                   reconciled: box \"a\": owns \"x\" -> \"y\"\nplan \"c\" D2: not approved\n\
                   plan \"c\": not applied: fix the code or accept and amend the map\n";
        let lines = refusal(out).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].contains(": hard: ") && lines[1].ends_with("not approved") && lines[2].contains("not applied")
        );
        assert_eq!(refusal(""), None);
        assert_eq!(refusal("applied plan \"c\": 1 boxes added, 0 modified, 0 removed\n"), None);
    }

    #[test]
    fn the_guard_runs_no_planted_fsmonitor_and_refuses_a_moved_store_or_work_tree() {
        let dir = std::env::temp_dir().join(format!("plat-guard-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let run = |sh: &str, args: &[&str]| {
            let out = Command::new("sh").args(["-c", sh, "sh"]).args(args).current_dir(&dir).output().unwrap();
            out.status.code()
        };
        let git = |args: &str| assert_eq!(run(&format!("git {args}"), &[]), Some(0), "git {args}");
        let guard = |store: &str| run(&guarded("guard \"$1\""), &[store]);
        git("init -q");
        assert_eq!((guard(""), guard("/maps/ex")), (Some(0), Some(3)), "an in-repo clone");
        let ran = dir.join("ran");
        git(&format!("config core.fsmonitor \"sh -c 'touch {}; exit 1' --\"", ran.display()));
        git("ls-files --others");
        assert!(ran.exists(), "the planted fsmonitor runs for a plain git");
        std::fs::remove_file(&ran).unwrap();
        assert_eq!(run(&guarded("git ls-files --others"), &[]), Some(0));
        assert!(!ran.exists(), "no planted fsmonitor runs for plat's git");
        git("config plat.store /maps/ex");
        assert_eq!((guard("/maps/ex"), guard(""), guard("/maps/other")), (Some(0), Some(3), Some(3)));
        git(&format!("config core.worktree {}", dir.join("sub").display()));
        assert_eq!(guard("/maps/ex"), Some(3), "a moved work tree");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_candidate_without_the_plan_skips_the_apply() {
        let dir = std::env::temp_dir().join(format!("plat-apply-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir_all(dir.join("io")).unwrap();
        let part = PlatPart { card: "ex-1".into(), ends: vec![Sha::new("e1")], state: "/nowhere".into() };
        assert_eq!(apply(&dir, &dir.join("io"), &part, "ex-1").unwrap(), Vec::<String>::new());
        assert!(!dir.join("io/apply.out").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
