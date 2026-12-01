// fac-836: an Arena seat's wall. A side writes its own clone alone, seeing no git checkout but its own; a judge reads
// both sides' clones and writes neither; neither sends a command but its test runs.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

mod common;

#[cfg(feature = "faults")]
mod walled {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use mork_core::messages::places::Who;
    use mork_core::state::Change;
    use mork_types::arena::{Checks, End, Judge, Judging, Match, Pair, Side, Standing, Submission, Suite, Task};
    use mork_types::choice::{Rating, Topic};
    use mork_types::config::{Cli, Effort, SOL};
    use mork_types::reply::Role;
    use mork_types::state::{Choice, Owed, Place};
    use serde_json::{Value, json};

    use super::common::{self, Rig, wait_until};

    const LONG: Duration = Duration::from_secs(40);
    const SIDE: &str = "arena/match-1/a";
    const JUDGE: &str = "arena/match-1/judge-1";

    fn pair(words: &str) -> Pair {
        Pair::parse(words).unwrap()
    }

    fn task() -> Task {
        Task {
            project: "mork".into(),
            card: "fac-1".into(),
            title: "A landed card".into(),
            deliverable: 1,
            name: "The whole card".into(),
            topic: Topic::Backend,
            rating: Rating::of_tenths(30).unwrap(),
            start: "start1".into(),
            landed_ms: 1,
            tasks: vec!["Build it".into()],
        }
    }

    fn submitted(head: &str) -> Side {
        let mut s = Side::new(pair("codex gpt-6.2-sol high"), Standing { elo: 1000.0, price: 1.0, matches: 0 });
        let head = Some(head.to_owned());
        s.submission = Some(Submission {
            end: End::Built,
            head,
            files: 1,
            added: 1,
            removed: 0,
            cost_micros: 1,
            cost_unknown: false,
            ms: 1,
        });
        s.checks = Some(Checks::Ran { passed: true, findings: Vec::new() });
        s.suite = Some(Suite::Ran { passed: true, failures: Vec::new(), tail: Vec::new(), tests: Some(1) });
        s
    }

    // match-1, building or, with a judge, waiting for its vote.
    fn a_match(judged: bool) -> Match {
        let mut m = Match {
            id: "match-1".into(),
            task: task(),
            started_ms: 0,
            a: Side::new(pair("codex gpt-6.2-sol high"), Standing { elo: 1000.0, price: 1.0, matches: 0 }),
            b: Side::new(pair("codex gpt-6.2-sol xhigh"), Standing { elo: 1000.0, price: 1.0, matches: 0 }),
            judges: Vec::new(),
            verdict: None,
            cancelled_ms: None,
        };
        if judged {
            (m.a, m.b) = (submitted("headA"), submitted("headB"));
            m.judges.push(Judge { pair: pair(&format!("codex {SOL} high")), invited_ms: 0, state: Judging::Judging });
        }
        m
    }

    // The seat, owed a turn, on Sol through the codex fake.
    fn seat(key: &str, seat: &str, role: Role) -> Vec<Change> {
        let who = Who { key: key.into(), seat: seat.into(), role, place: key.into() };
        let mut a = mork_core::post::new_agent(&who);
        a.choice = Some(Choice { cli: Cli::Codex, model: SOL.into(), effort: Effort::High, by: "arena".into() });
        a.owed = Some(Owed::Wake);
        let open =
            mork_types::usage::Held { pool: "codex".into(), stance: mork_types::usage::Stance::Burn, until_ms: None };
        vec![Change::PutStance(open), Change::PutAgent(a), Change::PutPlace(Place { id: key.into(), next_number: 1 })]
    }

    // The git checkouts planted in the toolchain folder, dependency and build folders' included.
    const CHECKOUTS: [&str; 5] = ["landed", "nested/deeper/repo", "worktree", "node_modules/dep", "target/x"];

    // Both sides' clones, another card's clone, the project's checks checkout outside every toolchain folder, and a
    // toolchain folder holding git checkouts, a worktree and a plain tool.
    fn plant(rig: &Rig) -> PathBuf {
        let f = rig.fhome();
        for (side, text) in [("a", "side a"), ("b", "side b")] {
            std::fs::create_dir_all(f.join("arena/match-1").join(side)).unwrap();
            std::fs::write(f.join("arena/match-1").join(side).join("source"), text).unwrap();
        }
        std::fs::create_dir_all(f.join("clones/other-card")).unwrap();
        std::fs::write(f.join("clones/other-card/visible"), "whole").unwrap();
        let tools = rig.t.home().join("tools");
        for dir in CHECKOUTS.iter().filter(|d| **d != "worktree").map(|d| tools.join(d).join(".git")) {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(tools.join("worktree")).unwrap();
        std::fs::create_dir_all(tools.join("plain")).unwrap();
        std::fs::write(tools.join("worktree/.git"), "gitdir: /elsewhere/.git/worktrees/w").unwrap();
        for dir in CHECKOUTS {
            std::fs::write(tools.join(dir).join("landed.rs"), "the landed code").unwrap();
        }
        std::fs::write(tools.join("plain/tool"), "whole").unwrap();
        let cli = rig.t.home().join("cli");
        std::fs::write(&cli, "standalone CLI").unwrap();
        // The checks run from a folder below their checkout's root, which holds the landed code beside it.
        let checks = checks_checkout(rig);
        std::fs::create_dir_all(checks.join("tools")).unwrap();
        common::builds::git(&checks, &["init", "-q"]);
        std::fs::write(checks.join("landed.rs"), "the landed code").unwrap();
        let checks = format!("checks = {{ command = \"checks\", folder = \"{}\" }}", checks.join("tools").display());
        let cfg = rig.config(&checks).replacen(
            "toolchains = [",
            &format!("toolchains = [{{ path = \"{}\" }}, {{ path = \"{}\" }}, ", tools.display(), cli.display()),
            1,
        );
        rig.write_config(&cfg);
        tools
    }

    // The checks checkout's root, on a folder every wall shows, outside the toolchain folders.
    fn checks_checkout(rig: &Rig) -> PathBuf {
        rig.t.root.join("checks")
    }

    // What a sealed seat must not see: each planted checkout's code, the checks checkout's included.
    fn landed(rig: &Rig, tools: &Path) -> Vec<String> {
        let mut out: Vec<String> = CHECKOUTS.iter().map(|d| path(&tools.join(d).join("landed.rs"))).collect();
        out.push(path(&checks_checkout(rig).join("landed.rs")));
        out
    }

    fn path(p: &Path) -> String {
        p.display().to_string()
    }

    // The seat's turn, played as `steps`, and its out lines once each of `kinds` is written, as often as listed.
    fn turn(rig: &mut Rig, key: &str, steps: Value, kinds: &[&str]) -> Vec<Value> {
        let mut steps = steps.as_array().cloned().unwrap();
        steps.push(json!({"do": "hang"}));
        rig.scenario(json!([{"agent": key, "steps": steps}]));
        rig.start();
        let lines = || {
            let job = rig.jobs(key).into_iter().next()?;
            let out = rig.out_lines(&job);
            let count = |k: &&str| out.iter().filter(|v| v["type"] == *k).count();
            kinds.iter().all(|k| count(k) >= kinds.iter().filter(|x| *x == k).count()).then_some(out)
        };
        wait_until(&format!("{key}'s wall probe"), LONG, || lines().is_some());
        let out = lines().unwrap();
        let cancel = rig.send(json!({"arena.cancel": {"match": "match-1"}}));
        assert!(cancel.get("ok").is_some(), "{cancel}");
        // Its seat gone, a settled turn is no longer loaded: every job left is unsettled.
        wait_until("the match's turns stopped", LONG, || rig.state().jobs.values().all(|j| j.settled.is_some()));
        out
    }

    fn hidden_checkouts(r: &Value, rig: &Rig, tools: &Path) {
        for code in landed(rig, tools) {
            assert_eq!(r["exists"][&code], false, "{code}: {r}");
        }
        assert_eq!(r["read"][path(&tools.join("plain/tool"))], "READ whole", "{r}");
        assert_eq!(r["read"][path(&rig.t.home().join("cli"))], "READ standalone CLI", "{r}");
    }

    #[test]
    fn a_sides_wall_shows_its_own_clone_alone_and_it_sends_only_its_test_runs() {
        if common::wall_test("fac-836 side") {
            return;
        }
        let mut rig = Rig::new();
        let tools = plant(&rig);
        let mut changes = vec![Change::PutMatch(Box::new(a_match(false)))];
        changes.extend(seat(SIDE, "builder", Role::Side));
        rig.put(changes);
        let f = rig.fhome();
        let (own, other) = (f.join("arena/match-1/a"), f.join("arena/match-1/b"));
        let mut exists = vec![path(&other.join("source")), path(&f.join("clones/other-card/visible"))];
        exists.extend(landed(&rig, &tools));
        let spec = json!({
            "read": [path(&own.join("source")), path(&tools.join("plain/tool")), path(&rig.t.home().join("cli"))],
            "exists": exists, "writable": [path(&own)],
        });
        let refused = [
            json!({"say": {"place": "main", "kind": "request", "text": "Is the filter per project?"}}),
            json!({"memory.search": {"words": "filter"}}),
            json!({"test.lease": {"kind": "checks", "command": []}}),
        ];
        let mut steps = vec![json!({"do": "probe", "spec": spec})];
        steps.extend(refused.iter().map(|c| json!({"do": "ctl", "args": ["--json", c.to_string()]})));
        let out = turn(&mut rig, SIDE, Value::Array(steps), &["probe", "fake-ctl", "fake-ctl", "fake-ctl"]);
        let r = out.iter().find(|v| v["type"] == "probe").unwrap();
        assert_eq!(r["read"][path(&own.join("source"))], "READ side a", "{r}");
        assert_eq!(r["writable"][path(&own)], "WROTE", "{r}");
        assert_eq!(r["exists"][path(&other.join("source"))], false, "the other side's clone: {r}");
        assert_eq!(r["exists"][path(&f.join("clones/other-card/visible"))], false, "another card's clone: {r}");
        hidden_checkouts(r, &rig, &tools);
        let ctl: Vec<&Value> = out.iter().filter(|v| v["type"] == "fake-ctl").collect();
        assert_eq!(ctl.len(), refused.len(), "{out:?}");
        for line in ctl {
            assert_ne!(line["code"], 0, "{line}");
            let said =
                format!("{}{}", line["out"].as_str().unwrap_or_default(), line["err"].as_str().unwrap_or_default());
            assert!(said.contains("\"buzz\"") && said.contains("An Arena seat sends no"), "{line}");
        }
    }

    #[test]
    fn a_judges_wall_reads_both_sides_clones_and_writes_neither() {
        if common::wall_test("fac-836 judge") {
            return;
        }
        let mut rig = Rig::new();
        let tools = plant(&rig);
        let mut changes = vec![Change::PutMatch(Box::new(a_match(true)))];
        changes.extend(seat(JUDGE, "reviewer", Role::Judge));
        rig.put(changes);
        let f = rig.fhome();
        let (a, b) = (f.join("arena/match-1/a"), f.join("arena/match-1/b"));
        let mut exists = vec![path(&f.join("clones/other-card/visible"))];
        exists.extend(landed(&rig, &tools));
        let spec = json!({
            "read": [
                path(&a.join("source")), path(&b.join("source")), path(&tools.join("plain/tool")),
                path(&rig.t.home().join("cli")),
            ],
            "exists": exists, "writable": [path(&a), path(&b), path(&f.join("arena/match-1"))],
        });
        let out = turn(&mut rig, JUDGE, json!([{"do": "probe", "spec": spec}]), &["probe"]);
        let r = out.iter().find(|v| v["type"] == "probe").unwrap();
        assert_eq!(
            (r["read"][path(&a.join("source"))].as_str(), r["read"][path(&b.join("source"))].as_str()),
            (Some("READ side a"), Some("READ side b")),
            "{r}"
        );
        for dir in [&a, &b, &f.join("arena/match-1")] {
            assert_eq!(r["writable"][path(dir)], "EROFS", "{}: {r}", dir.display());
        }
        assert_eq!(r["exists"][path(&f.join("clones/other-card/visible"))], false, "{r}");
        hidden_checkouts(r, &rig, &tools);
    }

    #[test]
    fn a_toolchain_folder_that_cant_be_read_is_shown_empty_and_the_wall_starts() {
        if common::wall_test("fac-836 unreadable") {
            return;
        }
        let mut rig = Rig::new();
        let tools = plant(&rig);
        // One the scan can enter but not list, its checkout reachable by name if it were shown, and one shut whole.
        let (unlisted, shut) = (tools.join("plain/unlisted"), tools.join("plain/shut"));
        std::fs::create_dir_all(unlisted.join("repo/.git")).unwrap();
        std::fs::write(unlisted.join("repo/landed.rs"), "the landed code").unwrap();
        std::fs::create_dir_all(&shut).unwrap();
        std::fs::write(shut.join("landed.rs"), "the landed code").unwrap();
        let mode = |dir: &Path, mode: u32| {
            std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        };
        mode(&unlisted, 0o100);
        mode(&shut, 0o000);
        let mut changes = vec![Change::PutMatch(Box::new(a_match(false)))];
        changes.extend(seat(SIDE, "builder", Role::Side));
        rig.put(changes);
        let hidden = [path(&unlisted.join("repo/landed.rs")), path(&shut.join("landed.rs"))];
        let spec = json!({"read": [path(&tools.join("plain/tool"))], "exists": hidden});
        let out = turn(&mut rig, SIDE, json!([{"do": "probe", "spec": spec}]), &["probe"]);
        mode(&unlisted, 0o755);
        mode(&shut, 0o755);
        let r = out.iter().find(|v| v["type"] == "probe").unwrap();
        for file in &hidden {
            assert_eq!(r["exists"][file], false, "{file}: {r}");
        }
        assert_eq!(r["read"][path(&tools.join("plain/tool"))], "READ whole", "{r}");
    }
}
