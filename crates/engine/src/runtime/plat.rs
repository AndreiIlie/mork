// A plat card's jobs (fac-945): the check of its builder's draft before its recap is offered, the stamp of the draft as
// offered at its plan's approve, and plat verify of each built head. Each runs walled in the card's clone.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use mork_core::decide::JobEnd;
use mork_types::config::ProjectConfig as Project;
use mork_types::job::JobKind;
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

use super::Engine;
use super::work::{Plan, failed, finished, plan};
use super::work_end::read_report;
use crate::paths::Home;

// What the check writes in its `io/`: a marker for a draft that is no regular file, else plat's report.
const NO_DRAFT: &str = "no-draft";
const REPORT: &str = "check.json";

// The draft is copied to the sealed snapshot only when it is a regular file, and checked there.
const CHECK: &str = r#"draft="$1" snap="$2" io="$3"
if [ -L "$draft" ] || [ ! -f "$draft" ]; then : > "$io/no-draft"; exit 0; fi
cp "$draft" "$snap" && plat check --json --draft "$snap" > "$io/check.json""#;

// The snapshot replaces any file or link at its place in the plans folder; plat's words go to the job's error log.
const APPROVE: &str = r#"snap="$1" plans="$2" card="$3" n="$4"
export XDG_STATE_HOME="$5"
mkdir -p "$plans" && rm -f "$plans/$card.json" && cp "$snap" "$plans/$card.json" && plat approve "$card" "$n" 1>&2"#;

// What the verify writes in its `io/`: a marker for a stamped plan the engine couldn't pin, else plat's report.
const NO_PLAN: &str = "no-plan";
const VERIFIED: &str = "verify.json";

// plat verify of the pinned copy, reading plat's approvals where the stamp wrote them.
const VERIFY: &str = r#"pinned="$1" io="$2"
export XDG_STATE_HOME="$3"
if [ ! -f "$pinned" ]; then : > "$io/no-plan"; exit 0; fi
plat verify --json --draft "$pinned" > "$io/verify.json""#;

fn offered(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("offered")
}

fn snapshot(home: &Home, card: &str) -> PathBuf {
    offered(home, card).join(format!("{card}.json"))
}

fn pinned(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("verify").join(format!("{card}.json"))
}

// The stamped plan as its folder and its name beneath it, and as the builder's wall shows it: the store's, or the clone's.
fn stamped(project: &Project, clone: &str, card: &str) -> (PathBuf, PathBuf, String) {
    let name = format!("{card}.json");
    match &project.plat_store {
        Some(store) => (store.into(), Path::new("plans").join(&name), format!("{store}/plans/{name}")),
        None => (clone.into(), Path::new(".plat/plans").join(&name), format!(".plat/plans/{name}")),
    }
}

fn folder(path: &Path) -> Result<String, String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

impl Engine {
    /// A plat job's plan, its folders made first: the clone it runs in is the card's.
    pub(super) fn plan_plat(&self, purpose: &Purpose) -> Result<Plan, String> {
        let card = purpose.card().ok_or("a plat job has a card")?;
        let c = self.card(card)?;
        let project = (c.project.as_str(), &self.project(&c.project)?);
        let clone = self.clone_dir(card.as_str()).display().to_string();
        match purpose {
            Purpose::PlatCheck { .. } => {
                let drafts = Path::new(card.as_str()).join("plat");
                crate::seat_homes::mkdir(&self.opts.home.work(), &drafts).map_err(|e| e.to_string())?;
                check_plan(&self.opts.home, purpose, project, clone)
            }
            Purpose::PlatApprove { deliverable, .. } => {
                approve_plan(&self.opts.home, purpose, project, clone, *deliverable)
            }
            Purpose::PlatVerify { .. } => verify_plan(&self.opts.home, purpose, project, clone),
            _ => Err("not a plat job".into()),
        }
    }

    /// plat verify's end, its stamped plan named as the builder's wall shows it.
    pub(super) fn plat_verified(&self, card: &CardId, n: usize, io: &Path, exit: (i32, &str)) -> JobEnd {
        let project = self.card(card).and_then(|c| self.project(&c.project));
        match project {
            Ok(project) => verified(&stamped(&project, "", card.as_str()).2, n, io, exit),
            Err(why) => failed(why),
        }
    }
}

// The clone, the draft's folder and the store read-only; the snapshot's sealed folder writable.
pub(super) fn check_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
) -> Result<Plan, String> {
    let card = purpose.card().ok_or("a plat job has a card")?.as_str();
    let draft = home.plat_draft(card);
    let drafts = draft.parent().ok_or("the draft is in a folder")?.display().to_string();
    let snap = snapshot(home, card).display().to_string();
    let argv = ["sh", "-c", CHECK, "sh", &draft.display().to_string(), &snap, "{io}"].map(str::to_owned).to_vec();
    let mut pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(drafts);
    pl = pl.rw(folder(&offered(home, card))?).in_clone(clone);
    Ok(match &project.plat_store {
        Some(store) => pl.ro(store.clone()),
        None => pl,
    })
}

// The snapshot read-only, plat's state writable; the plans folder's store, or the clone holding it, writable.
pub(super) fn approve_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
    deliverable: usize,
) -> Result<Plan, String> {
    let card = purpose.card().ok_or("a plat job has a card")?.as_str();
    let state = folder(&home.plat(card).join("state"))?;
    let (plans, kept) = match &project.plat_store {
        Some(store) => (format!("{store}/plans"), store.clone()),
        None => (".plat/plans".to_owned(), clone.clone()),
    };
    let snap = snapshot(home, card).display().to_string();
    let n = deliverable.to_string();
    let argv = ["sh", "-c", APPROVE, "sh", &snap, &plans, card, &n, &state].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(offered(home, card).display().to_string());
    let pl = if kept == clone { pl } else { pl.ro(clone.clone()) };
    Ok(pl.rw(kept).rw(state).in_clone(clone))
}

// The clone, the pinned plan, plat's approvals and the store read-only: plat verify writes only its report.
pub(super) fn verify_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
) -> Result<Plan, String> {
    let Purpose::PlatVerify { card, ends } = purpose else { return Err("not plat verify".into()) };
    let card = card.as_str();
    let dir = folder(&home.plat(card).join("verify"))?;
    let state = folder(&home.plat(card).join("state"))?;
    let (root, rel, _) = stamped(project, &clone, card);
    write_pinned(&pinned(home, card), (&root, &rel), ends)?;
    let pinned = pinned(home, card).display().to_string();
    let argv = ["sh", "-c", VERIFY, "sh", &pinned, "{io}", &state].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(dir).ro(state).in_clone(clone);
    Ok(match &project.plat_store {
        Some(store) => pl.ro(store.clone()),
        None => pl,
    })
}

// The stamped plan pinned for the verify, or no pinned copy when it can't be read or pinned.
fn write_pinned(to: &Path, (root, rel): (&Path, &Path), ends: &[Sha]) -> Result<(), String> {
    let text = crate::files::read_to_string_beneath(root, rel).ok();
    let written = match text.as_deref().and_then(|t| pin(t, ends)) {
        Some(text) => std::fs::write(to, text),
        None => std::fs::remove_file(to).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    written.map_err(|e| format!("{}: {e}", to.display()))
}

// Deliverable i's end_commit pinned to `ends[i]` and every start_commit dropped, as it isn't in plat's fingerprint and
// would narrow a range; None for a plan that isn't one or has fewer deliverables than `ends`.
fn pin(text: &str, ends: &[Sha]) -> Option<String> {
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

/// plat verify's end: the text of each hard finding, or one for a stamped plan that couldn't be pinned. No report, or
/// an exit other than 0 or 1, is the run's own failure.
pub(super) fn verified(shown: &str, n: usize, io: &Path, (code, words): (i32, &str)) -> JobEnd {
    if crate::files::regular_file_beneath(io, Path::new(NO_PLAN)).is_ok() {
        let finding =
            format!("the stamped plan {shown} is missing, isn't a plan, or holds fewer than {n} deliverables");
        return finished(json!({"findings": [finding]}));
    }
    if !matches!(code, 0 | 1) {
        return failed(words.to_owned());
    }
    let Some(found) = read_report(io, VERIFIED).and_then(|r| r.get("findings").and_then(Value::as_array).cloned())
    else {
        return failed(format!("plat verify wrote no report: {words}"));
    };
    let hard = found.iter().filter(|f| f["class"].as_str() == Some("hard"));
    let texts: Vec<&str> = hard.filter_map(|f| f["text"].as_str()).collect();
    finished(json!({"findings": texts}))
}

/// The check's end: the draft's own problems, a missing draft one of them, and one for a count of deliverables other
/// than the card's current number. No report, or an exit other than 0 or 1, is the check's own failure.
pub(super) fn checked(home: &Home, card: &str, deliverable: usize, io: &Path, (code, words): (i32, &str)) -> JobEnd {
    if crate::files::regular_file_beneath(io, Path::new(NO_DRAFT)).is_ok() {
        return finished(json!({"problems": [format!("no draft plan at {}", home.plat_draft(card).display())]}));
    }
    if !matches!(code, 0 | 1) {
        return failed(words.to_owned());
    }
    let Some(found) = read_report(io, REPORT).and_then(|r| r.get("problems").and_then(Value::as_array).cloned()) else {
        return failed(format!("plat check wrote no report: {words}"));
    };
    let file = snapshot(home, card).display().to_string();
    let mut problems: Vec<String> = found
        .iter()
        .filter(|p| p["file"].as_str() == Some(file.as_str()))
        .filter_map(|p| p["problem"].as_str().map(str::to_owned))
        .collect();
    let named = format!("{card}.json");
    let text = crate::files::read_to_string_beneath(&offered(home, card), Path::new(&named)).unwrap_or_default();
    let count = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["deliverables"].as_array().map(Vec::len));
    if let Some(count) = count.filter(|c| *c != deliverable) {
        problems.push(format!(
            "the draft has {count} deliverables and needs {deliverable}: one for each of the card's deliverables up \
             to this one"
        ));
    }
    finished(json!({"problems": problems}))
}

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;
    use mork_types::CardId;

    fn home() -> Home {
        Home::new(std::env::temp_dir().join(format!("plat-jobs-{}", crate::random::uuid().unwrap())))
    }

    fn project(store: Option<&str>) -> Project {
        serde_json::from_value(json!({
            "repo": "/repo", "test": "cargo test", "plat_store": store,
            "board": {"kind": "markdown", "path": "/board"}
        }))
        .unwrap()
    }

    fn problems(end: JobEnd) -> Vec<String> {
        match end {
            JobEnd::Finished { reply: Ok(v), .. } => serde_json::from_value(v["problems"].clone()).unwrap(),
            other => panic!("not a finished check: {other:?}"),
        }
    }

    #[test]
    fn only_the_stamp_writes_the_plans_folder_and_plats_state() {
        let home = home();
        let card = CardId::new("ex-1");
        let clone = home.clones().join("ex-1").display().to_string();
        let (offered, state) = (offered(&home, "ex-1").display().to_string(), home.plat("ex-1").join("state"));
        let drafts = home.work().join("ex-1/plat").display().to_string();
        let state = state.display().to_string();
        for store in [None, Some("/maps/ex")] {
            let project = project(store);
            let check = Purpose::PlatCheck { card: card.clone(), deliverable: 2 };
            let pl = check_plan(&home, &check, ("ex", &project), clone.clone()).unwrap();
            assert_eq!(pl.read_write, std::slice::from_ref(&offered), "{store:?}");
            let mut read = vec![clone.clone(), drafts.clone()];
            read.extend(store.map(str::to_owned));
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));

            let stamp = Purpose::PlatApprove { card: card.clone(), deliverable: 2 };
            let pl = approve_plan(&home, &stamp, ("ex", &project), clone.clone(), 2).unwrap();
            let kept = store.map_or_else(|| clone.clone(), str::to_owned);
            assert_eq!(pl.read_write, [kept, state.clone()], "{store:?}");
            let mut read = vec![offered.clone()];
            read.extend(store.map(|_| clone.clone()));
            assert_eq!(pl.read_only, read, "{store:?}");
            let plans = store.map_or_else(|| ".plat/plans".to_owned(), |s| format!("{s}/plans"));
            let snap = format!("{offered}/ex-1.json");
            assert_eq!(pl.argv[3..], ["sh", &snap, &plans, "ex-1", "2", &state], "{store:?}");
            assert!(pl.argv[2].contains("export XDG_STATE_HOME=\"$5\""));

            let verify = Purpose::PlatVerify { card: card.clone(), ends: vec![Sha::new("a".repeat(40))] };
            let pl = verify_plan(&home, &verify, ("ex", &project), clone.clone()).unwrap();
            assert!(pl.read_write.is_empty(), "{store:?}");
            let pinned = home.plat("ex-1").join("verify");
            let mut read = vec![clone.clone(), pinned.display().to_string(), state.clone()];
            read.extend(store.map(str::to_owned));
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));
            let pinned = pinned.join("ex-1.json").display().to_string();
            assert_eq!(pl.argv[3..], ["sh", &pinned, "{io}", &state], "{store:?}");
            assert!(pl.argv[2].contains("export XDG_STATE_HOME=\"$3\""));
        }
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    fn findings(end: JobEnd) -> Vec<String> {
        match end {
            JobEnd::Finished { reply: Ok(v), .. } => serde_json::from_value(v["findings"].clone()).unwrap(),
            other => panic!("not a finished verify: {other:?}"),
        }
    }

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
        assert_eq!(
            pin(&stamped.to_string(), &[d1.clone(), d2.clone(), d1.clone()]),
            None,
            "a plan short of the card's"
        );
        assert_eq!(pin("not json", std::slice::from_ref(&d1)), None);

        let home = home();
        let clone = home.root().join("clone");
        let to = home.root().join("ex-1.json");
        std::fs::create_dir_all(clone.join(".plat/plans")).unwrap();
        std::fs::write(clone.join(".plat/plans/ex-1.json"), stamped.to_string()).unwrap();
        let rel = Path::new(".plat/plans/ex-1.json");
        write_pinned(&to, (&clone, rel), std::slice::from_ref(&d1)).unwrap();
        assert!(to.is_file());
        std::fs::remove_file(clone.join(rel)).unwrap();
        write_pinned(&to, (&clone, rel), &[d1]).unwrap();
        assert!(!to.exists(), "a plan that can't be pinned leaves no older copy to verify");
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_verify_keeps_its_hard_findings() {
        let home = home();
        let io = home.root().join("io");
        std::fs::create_dir_all(&io).unwrap();
        let report = json!({"findings": [
            {"class": "hard", "problem": "missing", "text": "plan \"ex-1\" D1: box \"a\": route \"POST /a\": missing"},
            {"class": "soft", "problem": "renamed", "text": "a soft rename"},
            {"class": null, "problem": "stale", "text": "a stale box"}
        ], "plans": 1, "stale_boxes": 1});
        std::fs::write(io.join(VERIFIED), report.to_string()).unwrap();
        let shown = ".plat/plans/ex-1.json";
        assert_eq!(
            findings(verified(shown, 1, &io, (1, ""))),
            ["plan \"ex-1\" D1: box \"a\": route \"POST /a\": missing"]
        );
        assert!(matches!(verified(shown, 1, &io, (2, "boom")), JobEnd::Failed { words } if words == "boom"));
        std::fs::remove_file(io.join(VERIFIED)).unwrap();
        assert!(matches!(verified(shown, 1, &io, (1, "plat: no plat map here")), JobEnd::Failed { .. }));
        std::fs::write(io.join(NO_PLAN), "").unwrap();
        let short =
            "the stamped plan .plat/plans/ex-1.json is missing, isn't a plan, or holds fewer than 2 deliverables";
        assert_eq!(findings(verified(shown, 2, &io, (0, ""))), [short]);
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn a_check_keeps_its_drafts_own_problems() {
        let home = home();
        let io = home.root().join("io");
        std::fs::create_dir_all(&io).unwrap();
        std::fs::create_dir_all(offered(&home, "ex-1")).unwrap();
        let snap = snapshot(&home, "ex-1");
        let report = json!({"problems": [
            {"file": snap.display().to_string(), "problem": "box \"a\" is added twice"},
            {"file": ".plat/plans/ex-2.json", "problem": "another card's stale plan"}
        ]});
        std::fs::write(io.join(REPORT), report.to_string()).unwrap();
        std::fs::write(&snap, json!({"title": "t", "deliverables": [{}, {}]}).to_string()).unwrap();
        let found = problems(checked(&home, "ex-1", 2, &io, (1, "")));
        assert_eq!(found, ["box \"a\" is added twice"]);
        let found = problems(checked(&home, "ex-1", 1, &io, (1, "")));
        assert_eq!(
            found[1],
            "the draft has 2 deliverables and needs 1: one for each of the card's deliverables up to this one"
        );
        assert!(matches!(checked(&home, "ex-1", 2, &io, (2, "boom")), JobEnd::Failed { words } if words == "boom"));
        std::fs::remove_file(io.join(REPORT)).unwrap();
        assert!(matches!(checked(&home, "ex-1", 2, &io, (0, "")), JobEnd::Failed { .. }));
        std::fs::write(io.join(NO_DRAFT), "").unwrap();
        let missing = format!("no draft plan at {}", home.work().join("ex-1/plat/ex-1.json").display());
        assert_eq!(problems(checked(&home, "ex-1", 2, &io, (0, ""))), [missing]);
        std::fs::remove_dir_all(home.root()).unwrap();
    }
}
