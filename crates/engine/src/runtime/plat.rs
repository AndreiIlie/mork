// A plat card's jobs (fac-945), each walled in its clone: its draft's check and stamp, plat verify of each built head,
// plat apply onto a plat store once the card landed, and its map's plat serve and its plan's plat amend (fac-946).

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use mork_core::decide::JobEnd;
use mork_types::config::ProjectConfig as Project;
use mork_types::job::JobKind;
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId, Sha};
use serde_json::{Value, json};

use super::Engine;
use super::work::{Plan, failed, finished, plan, plan_of};
use super::work_end::read_report;
use crate::jobs::plat_apply::guarded;
use crate::paths::Home;

// What the check writes in its `io/`: a marker for a draft that is no regular file, else plat's report.
const NO_DRAFT: &str = "no-draft";
const REPORT: &str = "check.json";

// The draft is copied to the sealed snapshot only when it is a regular file, and checked there.
const CHECK: &str = r#"draft="$1" snap="$2" io="$3"
guard "$4"
if [ -L "$draft" ] || [ ! -f "$draft" ]; then : > "$io/no-draft"; exit 0; fi
cp "$draft" "$snap" && plat check --json --draft "$snap" > "$io/check.json""#;

// The snapshot replaces any file or link at its place in the plans folder; plat's words go to the job's error log.
const APPROVE: &str = r#"snap="$1" plans="$2" card="$3" n="$4"
export XDG_STATE_HOME="$5"
guard "$6"
mkdir -p "$plans" && rm -f "$plans/$card.json" && cp "$snap" "$plans/$card.json" && plat approve "$card" "$n" 1>&2"#;

// What the verify writes in its `io/`: a marker for a stamped plan the engine couldn't pin, else plat's report.
const NO_PLAN: &str = "no-plan";
const VERIFIED: &str = "verify.json";

// plat verify of the pinned copy, reading plat's approvals where the stamp wrote them.
const VERIFY: &str = r#"pinned="$1" io="$2"
export XDG_STATE_HOME="$3"
guard "$4"
if [ ! -f "$pinned" ]; then : > "$io/no-plan"; exit 0; fi
plat verify --json --draft "$pinned" > "$io/verify.json""#;

// What the amend writes in its `io/`: plat's own lines, its refusal's among them.
const AMENDED: &str = "amend.out";

// plat amend of the stamped plan in its plans folder to the built working tree, approved again where the stamp wrote.
const AMEND: &str = r#"card="$1" n="$2" io="$3"
export XDG_STATE_HOME="$4"
guard "$5"
plat amend "$card" "$n" --approve > "$io/amend.out""#;

// What the apply writes in its `io/`: plat's own words, or the marker of a plan the engine couldn't pin.
const APPLIED: &str = "apply.out";

// The pinned copy replaces the store's plan in one rename, so no failure leaves it missing, then plat apply folds it
// into the store's map, one apply at a time.
const APPLY: &str = r#"pinned="$1" store="$2" card="$3" main="$4" io="$5"
export XDG_STATE_HOME="$6"
guard "$store"
if [ ! -f "$pinned" ]; then : > "$io/no-plan"; exit 0; fi
new=$(mktemp "$store/plans/.$card.XXXXXX") && cp "$pinned" "$new" && mv -f "$new" "$store/plans/$card.json" &&
flock "$store" plat apply "$card" --main "$main" > "$io/apply.out""#;

// plat serve's embed mode on the engine's port, framed by the window's origins alone: the served copy stands in for the
// card's plan, and plat reads its approvals, writing nothing.
const SERVE: &str = r#"port="$1" web="$2" draft="$3"
export XDG_STATE_HOME="$4"
guard "$5"
exec plat serve --embed --port "$port" --parent "http://127.0.0.1:$web" --parent "http://localhost:$web" --draft "$draft""#;

fn offered(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("offered")
}

fn snapshot(home: &Home, card: &str) -> PathBuf {
    offered(home, card).join(format!("{card}.json"))
}

fn stamp_copy(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("stamp").join(format!("{card}.json"))
}

fn pinned(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("verify").join(format!("{card}.json"))
}

fn apply_pinned(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("apply").join(format!("{card}.json"))
}

fn served(home: &Home, card: &str) -> PathBuf {
    home.plat(card).join("view").join(format!("{card}.json"))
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
            Purpose::PlatAmend { deliverable, .. } => {
                amend_plan(&self.opts.home, purpose, project, clone, *deliverable)
            }
            Purpose::PlatApply { .. } => {
                let branch = c.branch.clone().unwrap_or_else(|| card.as_str().to_owned());
                apply_plan(&self.opts.home, purpose, project, clone, &branch)
            }
            _ => Err("not a plat job".into()),
        }
    }

    /// plat apply's end after landing, its stamped plan named in the store.
    pub(super) fn plat_applied(&self, card: &CardId, n: usize, io: &Path, exit: (i32, &str)) -> JobEnd {
        let project = self.card(card).and_then(|c| self.project(&c.project));
        match project {
            Ok(project) => applied(&stamped(&project, "", card.as_str()).2, n, io, exit),
            Err(why) => failed(why),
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
    let (script, store) = (guarded(CHECK), project.plat_store.clone().unwrap_or_default());
    let argv =
        ["sh", "-c", &script, "sh", &draft.display().to_string(), &snap, "{io}", &store].map(str::to_owned).to_vec();
    let mut pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(drafts);
    pl = pl.rw(folder(&offered(home, card))?).in_clone(clone);
    Ok(match &project.plat_store {
        Some(store) => pl.ro(store.clone()),
        None => pl,
    })
}

// The snapshot, its start commits cleared so plat stamps each base_commit at HEAD, read-only; plat's state writable;
// the plans folder's store, or the clone holding it, writable.
pub(super) fn approve_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
    deliverable: usize,
) -> Result<Plan, String> {
    let card = purpose.card().ok_or("a plat job has a card")?.as_str();
    let state = folder(&home.plat(card).join("state"))?;
    let dir = folder(&home.plat(card).join("stamp"))?;
    let (plans, kept) = match &project.plat_store {
        Some(store) => (format!("{store}/plans"), store.clone()),
        None => (".plat/plans".to_owned(), clone.clone()),
    };
    let named = format!("{card}.json");
    write_pinned(&stamp_copy(home, card), (&offered(home, card), Path::new(&named)), &[])?;
    let snap = stamp_copy(home, card).display().to_string();
    let n = deliverable.to_string();
    let (script, store) = (guarded(APPROVE), project.plat_store.clone().unwrap_or_default());
    let argv = ["sh", "-c", &script, "sh", &snap, &plans, card, &n, &state, &store].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(dir);
    let pl = if kept == clone { pl } else { pl.ro(clone.clone()) };
    Ok(pl.rw(kept).rw(state).in_clone(clone))
}

// plat's state and the plans folder's holder, the store or the clone, writable, as for the stamp: plat amend rewrites
// the plan and its approval. With a store, the clone it reads the built code from is read-only.
pub(super) fn amend_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
    deliverable: usize,
) -> Result<Plan, String> {
    let card = purpose.card().ok_or("a plat job has a card")?.as_str();
    let state = folder(&home.plat(card).join("state"))?;
    let n = deliverable.to_string();
    let (script, store) = (guarded(AMEND), project.plat_store.clone().unwrap_or_default());
    let argv = ["sh", "-c", &script, "sh", card, &n, "{io}", &state, &store].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name);
    let pl = match &project.plat_store {
        Some(store) => pl.ro(clone.clone()).rw(store.clone()),
        None => pl.rw(clone.clone()),
    };
    Ok(pl.rw(state).in_clone(clone))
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
    let (script, store) = (guarded(VERIFY), project.plat_store.clone().unwrap_or_default());
    let argv = ["sh", "-c", &script, "sh", &pinned, "{io}", &state, &store].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(dir).ro(state).in_clone(clone);
    Ok(match &project.plat_store {
        Some(store) => pl.ro(store.clone()),
        None => pl,
    })
}

// The card's clone at the landed head read-only, its pinned plan too; the store and plat's approvals writable, for plat
// apply folds the plan into the store's map, removes its plan file and forgets its approvals.
pub(super) fn apply_plan(
    home: &Home,
    purpose: &Purpose,
    (name, project): (&str, &Project),
    clone: String,
    branch: &str,
) -> Result<Plan, String> {
    let Purpose::PlatApply { card, ends, .. } = purpose else { return Err("not plat apply".into()) };
    let store = project.plat_store.clone().ok_or("the project has no plat store")?;
    let card = card.as_str();
    let dir = folder(&home.plat(card).join("apply"))?;
    let state = folder(&home.plat(card).join("state"))?;
    let (root, rel, _) = stamped(project, &clone, card);
    write_pinned(&apply_pinned(home, card), (&root, &rel), ends)?;
    let pinned = apply_pinned(home, card).display().to_string();
    let script = guarded(APPLY);
    let argv = ["sh", "-c", &script, "sh", &pinned, &store, card, branch, "{io}", &state].map(str::to_owned).to_vec();
    let pl = plan(purpose, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(dir).rw(state).rw(store);
    Ok(pl.in_clone(clone))
}

/// A card's map host (fac-946): plat serve on `port` in the clone, framed by the window on `web`; the clone, the served
/// copy's folder, plat's approvals and any store read-only, nothing writable.
pub(super) fn map_plan(
    home: &Home,
    card: &str,
    (name, project): (&str, &Project),
    clone: String,
    (port, web): (u16, u16),
) -> Result<Plan, String> {
    let view = folder(&home.plat(card).join("view"))?;
    let state = folder(&home.plat(card).join("state"))?;
    let draft = served(home, card).display().to_string();
    let (script, store) = (guarded(SERVE), project.plat_store.clone().unwrap_or_default());
    let (port, web) = (port.to_string(), web.to_string());
    let argv = ["sh", "-c", &script, "sh", &port, &web, &draft, &state, &store].map(str::to_owned).to_vec();
    let owner = AgentKey::new(format!("{card}/plat-map"));
    let pl = plan_of(owner, JobKind::Check, argv, &clone, name).ro(clone.clone()).ro(view).ro(state).in_clone(clone);
    Ok(match &project.plat_store {
        Some(store) => pl.ro(store.clone()),
        None => pl,
    })
}

/// Writes the plan a card's map serves, whole: the offered snapshot while its plan waits on its approve ask, else its
/// stamped plan pinned to `ends`, else none. Says whether there is one.
pub(super) fn write_served(
    home: &Home,
    (project, clone): (&Project, &str),
    card: &str,
    offer: bool,
    ends: &[Sha],
) -> Result<Option<String>, String> {
    folder(&home.plat(card).join("view"))?;
    let text = if offer {
        crate::files::read_to_string_beneath(&offered(home, card), Path::new(&format!("{card}.json"))).ok()
    } else {
        let (root, rel, _) = stamped(project, clone, card);
        let text = crate::files::read_to_string_beneath(&root, &rel).ok();
        text.as_deref().and_then(|t| crate::jobs::plat_apply::pin(t, ends))
    };
    let to = served(home, card);
    // plat reads it on every request, so it is replaced in one rename.
    let written = match &text {
        Some(text) => crate::files::write_whole(&to, text.as_bytes()),
        None => std::fs::remove_file(&to).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    let sha = text.as_deref().map(|t| crate::files::sha256_hex(t.as_bytes()));
    written.map(|()| sha).map_err(|e| format!("{}: {e}", to.display()))
}

// A plan pinned to `ends` at `to`, its start commits cleared, or no copy there when it can't be read or pinned.
fn write_pinned(to: &Path, (root, rel): (&Path, &Path), ends: &[Sha]) -> Result<(), String> {
    let text = crate::files::read_to_string_beneath(root, rel).ok();
    let written = match text.as_deref().and_then(|t| crate::jobs::plat_apply::pin(t, ends)) {
        Some(text) => std::fs::write(to, text),
        None => std::fs::remove_file(to).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    written.map_err(|e| format!("{}: {e}", to.display()))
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

/// plat amend's end: amended and approved again (exit 0, nothing to amend included), or refused with plat's lines
/// (exit 1). Any other exit is the run's own failure.
pub(super) fn amended(io: &Path, (code, words): (i32, &str)) -> JobEnd {
    if !matches!(code, 0 | 1) {
        return failed(words.to_owned());
    }
    let said = crate::files::read_to_string_beneath(io, Path::new(AMENDED)).unwrap_or_default();
    let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
    if code == 1 && lines.is_empty() {
        return failed(words.to_owned());
    }
    finished(json!({"amended": code == 0, "lines": lines}))
}

/// plat apply's end: applied, or refused with its blocking lines, one for a stamped plan that couldn't be pinned. Any
/// other exit, or a refusal plat didn't print, is the run's own failure.
pub(super) fn applied(shown: &str, n: usize, io: &Path, (code, words): (i32, &str)) -> JobEnd {
    if crate::files::regular_file_beneath(io, Path::new(NO_PLAN)).is_ok() {
        let finding =
            format!("the stamped plan {shown} is missing, isn't a plan, or holds fewer than {n} deliverables");
        return finished(json!({"applied": false, "findings": [finding]}));
    }
    if code == 0 {
        return finished(json!({"applied": true}));
    }
    let said = crate::files::read_to_string_beneath(io, Path::new(APPLIED)).unwrap_or_default();
    match crate::jobs::plat_apply::refusal(&said).filter(|_| code == 1) {
        Some(lines) => finished(json!({"applied": false, "findings": lines})),
        None => failed(words.to_owned()),
    }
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
            assert!(pl.argv[2].starts_with(&guarded("")) && pl.argv[2].contains("guard \"$4\""), "{store:?}");
            assert_eq!(pl.argv.last().map(String::as_str), Some(store.unwrap_or("")));
            let mut read = vec![clone.clone(), drafts.clone()];
            read.extend(store.map(str::to_owned));
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));

            let stamp = Purpose::PlatApprove { card: card.clone(), deliverable: 2 };
            let pl = approve_plan(&home, &stamp, ("ex", &project), clone.clone(), 2).unwrap();
            let kept = store.map_or_else(|| clone.clone(), str::to_owned);
            assert_eq!(pl.read_write, [kept, state.clone()], "{store:?}");
            let stamped = home.plat("ex-1").join("stamp").display().to_string();
            let mut read = vec![stamped.clone()];
            read.extend(store.map(|_| clone.clone()));
            assert_eq!(pl.read_only, read, "{store:?}");
            let plans = store.map_or_else(|| ".plat/plans".to_owned(), |s| format!("{s}/plans"));
            let snap = format!("{stamped}/ex-1.json");
            assert_eq!(pl.argv[3..], ["sh", &snap, &plans, "ex-1", "2", &state, store.unwrap_or("")], "{store:?}");
            assert!(pl.argv[2].contains("export XDG_STATE_HOME=\"$5\"\nguard \"$6\""));
            assert!(pl.argv[2].starts_with(&guarded("")));

            let verify = Purpose::PlatVerify { card: card.clone(), ends: vec![Sha::new("a".repeat(40))] };
            let pl = verify_plan(&home, &verify, ("ex", &project), clone.clone()).unwrap();
            assert!(pl.read_write.is_empty(), "{store:?}");
            let pinned = home.plat("ex-1").join("verify");
            let mut read = vec![clone.clone(), pinned.display().to_string(), state.clone()];
            read.extend(store.map(str::to_owned));
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));
            let pinned = pinned.join("ex-1.json").display().to_string();
            assert_eq!(pl.argv[3..], ["sh", &pinned, "{io}", &state, store.unwrap_or("")], "{store:?}");
            assert!(
                pl.argv[2].starts_with(&guarded(""))
                    && pl.argv[2].contains("export XDG_STATE_HOME=\"$3\"\nguard \"$4\"")
            );
        }
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_amend_writes_the_plans_holder_and_plats_state_alone() {
        let home = home();
        let clone = home.clones().join("ex-1").display().to_string();
        let state = home.plat("ex-1").join("state").display().to_string();
        let amend = Purpose::PlatAmend { card: CardId::new("ex-1"), deliverable: 2 };
        for store in [None, Some("/maps/ex")] {
            let pl = amend_plan(&home, &amend, ("ex", &project(store)), clone.clone(), 2).unwrap();
            let kept = store.map_or_else(|| clone.clone(), str::to_owned);
            assert_eq!(pl.read_write, [kept, state.clone()], "{store:?}");
            let read: Vec<String> = store.map(|_| clone.clone()).into_iter().collect();
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));
            assert_eq!(pl.argv[3..], ["sh", "ex-1", "2", "{io}", &state, store.unwrap_or("")], "{store:?}");
            let script = &pl.argv[2];
            assert!(
                script.starts_with(&guarded("")) && script.contains("export XDG_STATE_HOME=\"$4\"\nguard \"$5\"\n")
            );
            let run = "plat amend \"$card\" \"$n\" --approve > \"$io/amend.out\"";
            assert!(script.ends_with(run), "the guard runs first, then plat amend alone: {script}");
        }
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn an_amend_is_amended_refused_or_failed() {
        let home = home();
        let io = home.root().join("io");
        std::fs::create_dir_all(&io).unwrap();
        let result = |end: JobEnd| match end {
            JobEnd::Finished { reply: Ok(v), .. } => v,
            other => panic!("not a finished amend: {other:?}"),
        };
        std::fs::write(io.join(AMENDED), "plan \"ex-1\" D1: nothing to amend\nplan \"ex-1\" D1: re-approved\n")
            .unwrap();
        let v = result(amended(&io, (0, "")));
        assert_eq!((v["amended"].as_bool(), v["lines"].as_array().map(Vec::len)), (Some(true), Some(2)));
        std::fs::write(io.join(AMENDED), "plan \"ex-1\" D1: not amended: fix the code first\n").unwrap();
        let v = result(amended(&io, (1, "")));
        assert_eq!(v, json!({"amended": false, "lines": ["plan \"ex-1\" D1: not amended: fix the code first"]}));
        assert!(matches!(amended(&io, (2, "boom")), JobEnd::Failed { words } if words == "boom"));
        std::fs::write(io.join(AMENDED), "").unwrap();
        assert!(matches!(amended(&io, (1, "plat: no plan")), JobEnd::Failed { .. }), "plat's own error, no refusal");
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_stamp_copies_the_snapshot_without_its_start_commits() {
        let home = home();
        std::fs::create_dir_all(offered(&home, "ex-1")).unwrap();
        let draft = json!({"title": "t", "deliverables": [{"changes": [], "base_commit": "b1", "start_commit": "s1"}]});
        std::fs::write(snapshot(&home, "ex-1"), draft.to_string()).unwrap();
        let stamp = Purpose::PlatApprove { card: CardId::new("ex-1"), deliverable: 1 };
        approve_plan(&home, &stamp, ("ex", &project(None)), "/clone".into(), 1).unwrap();
        let copy: Value = serde_json::from_str(&std::fs::read_to_string(stamp_copy(&home, "ex-1")).unwrap()).unwrap();
        let plain = json!([{"changes": [], "base_commit": "b1"}]);
        assert_eq!(copy["deliverables"], plain, "with no start_commit, plat stamps base_commit at HEAD");
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    fn findings(end: JobEnd) -> Vec<String> {
        match end {
            JobEnd::Finished { reply: Ok(v), .. } => serde_json::from_value(v["findings"].clone()).unwrap(),
            other => panic!("not a finished verify: {other:?}"),
        }
    }

    #[test]
    fn a_stamped_plan_is_pinned_only_when_it_can_be() {
        let d1 = Sha::new("1".repeat(40));
        let stamped = json!({"title": "t", "deliverables": [{"changes": [], "start_commit": "s1"}]});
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
    fn the_map_host_reads_its_copy_and_writes_nothing() {
        let home = home();
        let clone = home.clones().join("ex-1").display().to_string();
        let view = home.plat("ex-1").join("view");
        let state = home.plat("ex-1").join("state").display().to_string();
        let draft = view.join("ex-1.json").display().to_string();
        for store in [None, Some("/maps/ex")] {
            let pl = map_plan(&home, "ex-1", ("ex", &project(store)), clone.clone(), (26001, 21000)).unwrap();
            assert!(pl.read_write.is_empty(), "{store:?}");
            let mut read = vec![clone.clone(), view.display().to_string(), state.clone()];
            read.extend(store.map(str::to_owned));
            assert_eq!(pl.read_only, read, "{store:?}");
            assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));
            assert_eq!(pl.owner.as_str(), "ex-1/plat-map");
            assert_eq!(pl.argv[3..], ["sh", "26001", "21000", &draft, &state, store.unwrap_or("")], "{store:?}");
            let script = &pl.argv[2];
            assert!(
                script.starts_with(&guarded("")) && script.contains("export XDG_STATE_HOME=\"$4\"\nguard \"$5\"\n")
            );
            let serve = "exec plat serve --embed --port \"$port\" --parent \"http://127.0.0.1:$web\" --parent \
                         \"http://localhost:$web\" --draft \"$draft\"";
            assert!(script.ends_with(serve), "the guard runs first, then plat serve alone: {script}");
        }
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_map_serves_the_offered_draft_else_the_pinned_stamp_else_none() {
        let home = home();
        let clone = home.root().join("clone");
        let (d1, d2) = (Sha::new("1".repeat(40)), Sha::new("2".repeat(40)));
        let draft = json!({"title": "t", "deliverables": [{"changes": [], "start_commit": "s1"}, {"changes": []}]});
        std::fs::create_dir_all(offered(&home, "ex-1")).unwrap();
        std::fs::write(snapshot(&home, "ex-1"), draft.to_string()).unwrap();
        let stamped =
            json!({"title": "stamped", "deliverables": [{"changes": [], "start_commit": "s1"}, {"changes": []}]});
        std::fs::create_dir_all(clone.join(".plat/plans")).unwrap();
        std::fs::write(clone.join(".plat/plans/ex-1.json"), stamped.to_string()).unwrap();
        let (project, at) = (project(None), clone.display().to_string());
        let shown = || std::fs::read_to_string(served(&home, "ex-1")).unwrap();

        let sha = write_served(&home, (&project, &at), "ex-1", true, std::slice::from_ref(&d1)).unwrap();
        assert_eq!(shown(), draft.to_string(), "the offered snapshot, as it was checked, never the stamped plan");
        assert_eq!(sha, Some(crate::files::sha256_hex(shown().as_bytes())), "the copy's sha256, as plat reports it");
        assert!(write_served(&home, (&project, &at), "ex-1", false, &[d1.clone(), d2.clone()]).unwrap().is_some());
        let pinned: Value = serde_json::from_str(&shown()).unwrap();
        assert_eq!(pinned["title"], "stamped");
        let ends = json!([{"changes": [], "end_commit": d1}, {"changes": [], "end_commit": d2}]);
        assert_eq!(pinned["deliverables"], ends, "the stamped plan, pinned to the verified heads");
        assert!(write_served(&home, (&project, &at), "ex-1", false, std::slice::from_ref(&d1)).unwrap().is_some());
        let pinned: Value = serde_json::from_str(&shown()).unwrap();
        assert_eq!(pinned["deliverables"], json!([{"changes": [], "end_commit": d1}, {"changes": []}]));

        std::fs::remove_file(clone.join(".plat/plans/ex-1.json")).unwrap();
        assert!(write_served(&home, (&project, &at), "ex-1", false, &[d1]).unwrap().is_none());
        assert!(!served(&home, "ex-1").exists(), "no plan, and no older copy");
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn the_apply_writes_the_store_and_plats_state_and_reads_the_clone() {
        let home = home();
        let card = CardId::new("ex-1");
        let clone = home.clones().join("ex-1").display().to_string();
        let state = home.plat("ex-1").join("state").display().to_string();
        let apply = Purpose::PlatApply { card: card.clone(), ends: vec![Sha::new("a".repeat(40))], keep: false };
        assert!(apply_plan(&home, &apply, ("ex", &project(None)), clone.clone(), "ex-1").is_err());
        let pl = apply_plan(&home, &apply, ("ex", &project(Some("/maps/ex"))), clone.clone(), "ex-1").unwrap();
        assert_eq!(pl.read_write, [state.clone(), "/maps/ex".to_owned()]);
        let pinned = home.plat("ex-1").join("apply");
        assert_eq!(pl.read_only, [clone.clone(), pinned.display().to_string()]);
        assert_eq!(pl.clone.as_deref(), Some(clone.as_str()));
        let pinned = pinned.join("ex-1.json").display().to_string();
        assert_eq!(pl.argv[3..], ["sh", &pinned, "/maps/ex", "ex-1", "ex-1", "{io}", &state]);
        assert!(
            pl.argv[2].starts_with(&guarded(""))
                && pl.argv[2].contains("export XDG_STATE_HOME=\"$6\"\nguard \"$store\"")
        );
        assert!(pl.argv[2].contains("flock \"$store\" plat apply"));
        std::fs::remove_dir_all(home.root()).unwrap();
    }

    #[test]
    fn an_apply_is_applied_refused_or_failed() {
        let home = home();
        let io = home.root().join("io");
        std::fs::create_dir_all(&io).unwrap();
        let shown = "/maps/ex/plans/ex-1.json";
        assert!(
            matches!(applied(shown, 1, &io, (0, "")), JobEnd::Finished { reply: Ok(v), .. } if v["applied"] == true)
        );
        let out = "plan \"ex-1\" D1: hard: a box it changes has changed since its approval\n\
                   plan \"ex-1\": not applied: fix the code or accept and amend the map\n";
        std::fs::write(io.join(APPLIED), out).unwrap();
        assert_eq!(findings(applied(shown, 1, &io, (1, ""))).len(), 2);
        assert!(matches!(applied(shown, 1, &io, (2, "boom")), JobEnd::Failed { words } if words == "boom"));
        std::fs::write(io.join(APPLIED), "").unwrap();
        assert!(matches!(applied(shown, 1, &io, (1, "plat: no plan")), JobEnd::Failed { .. }));
        std::fs::write(io.join(NO_PLAN), "").unwrap();
        let short =
            "the stamped plan /maps/ex/plans/ex-1.json is missing, isn't a plan, or holds fewer than 2 deliverables";
        assert_eq!(findings(applied(shown, 2, &io, (0, ""))), [short]);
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
