// Live cards taken over from the builds that ran a full card's install, checks and suite in its builder's container: what
// was under way, owed or held there goes on in a verification container of the card's own.

use mork_types::work::Purpose;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::Result;
use super::retired::owe_under_new_keys;

const LIVE_FULL: &str = "kind = 'card' AND json_extract(data, '$.mode') = 'full'
     AND json_extract(data, '$.stage') NOT IN ('done', 'closed')";

// A stopped card's checks may wait for its `resume` at another stage.
const AT_CHECKS: &str = "json_extract(data, '$.landing') IS NULL AND (json_extract(data, '$.stage') = 'checks'
     OR json_extract(data, '$.gates.checks_waiting') IS NOT NULL)";

/// Moves every live card over, `now` the time the moved ones were submitted.
pub(super) fn migrate(tx: &Transaction<'_>, now: i64) -> Result<()> {
    submit_checked(tx, now)?;
    drop_checks(tx)?;
    restart_runs(tx)?;
    unhold_candidates(tx)?;
    // A pass already names the image that a landing or a suite of its candidate is compared by.
    tx.execute(
        &format!(
            "UPDATE entities SET data = json_set(data, '$.landing.image', json_extract(data, '$.landing.pass.by.image'))
             WHERE {LIVE_FULL} AND json_extract(data, '$.landing.step') IN ('test', 'review', 'passed')
               AND json_extract(data, '$.landing.image') IS NULL
               AND json_extract(data, '$.landing.pass.by.image') IS NOT NULL"
        ),
        [],
    )?;
    owe_under_new_keys(tx)?;
    Ok(())
}

// A card whose head had its checks running, owed or held is submitted to its verification, which runs them.
fn submit_checked(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let moved = format!("SELECT id FROM entities WHERE {LIVE_FULL} AND {AT_CHECKS}");
    // A check still running frees its slot as it ends.
    tx.execute(
        &format!(
            "DELETE FROM entities WHERE kind = 'lease' AND json_extract(data, '$.card') IN ({moved})
               AND json_extract(data, '$.card') NOT IN (SELECT json_extract(data, '$.purpose.card') FROM jobs
                   WHERE status <> 'settled' AND json_extract(data, '$.purpose.purpose') = 'check')"
        ),
        [],
    )?;
    tx.execute(
        &format!(
            "UPDATE entities SET data = json_set(data, '$.open', json('false'))
             WHERE kind = 'ask' AND json_extract(data, '$.open') AND json_extract(data, '$.kind') = 'checks'
               AND json_extract(data, '$.card') IN ({moved})"
        ),
        [],
    )?;
    tx.execute(
        &format!(
            "UPDATE entities SET data = json_set(data, '$.stage', 'merging',
                 '$.landing', json_object('step', 'queued', 'at', ?1), '$.gates.passed', json_extract(data, '$.head'))
             WHERE {LIVE_FULL} AND {AT_CHECKS}"
        ),
        [now],
    )?;
    Ok(())
}

// INVARIANT: no purpose decodes `check`, so these rows would stop a load or an ended card's reads. One still running is
// stopped: its end starts the verification that waits for it.
fn drop_checks(tx: &Transaction<'_>) -> Result<()> {
    for sql in [
        "UPDATE jobs SET data = json_set(data, '$.purpose', json_object('purpose', 'train-run',
             'card', json_extract(data, '$.purpose.card'), 'commit', json_extract(data, '$.purpose.head'),
             'on', json_extract(data, '$.purpose.fork'), 'clone', 0, 'checks', json('true'), 'test', NULL),
             '$.stop_requested', json(iif(status = 'settled' AND NOT json_extract(data, '$.stop_requested'),
                 'false', 'true')))
         WHERE json_extract(data, '$.purpose.purpose') = 'check'",
        "DELETE FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') = 'check'",
        "UPDATE entities SET data = json_set(data, '$.failed_job', NULL)
         WHERE kind = 'card' AND json_extract(data, '$.failed_job.purpose') = 'check'",
        "UPDATE entities SET data = json_set(data, '$.gates.slot_wait', NULL)
         WHERE kind = 'card' AND json_extract(data, '$.gates.slot_wait.purpose') = 'check'",
    ] {
        tx.execute(sql, [])?;
    }
    Ok(())
}

// A current run in the builder's container is stopped, and waits for a slot under its candidate's next tag.
fn restart_runs(tx: &Transaction<'_>) -> Result<()> {
    let sql = format!(
        "SELECT j.id, c.id, json_extract(j.data, '$.purpose') FROM jobs AS j
         JOIN (SELECT id, data FROM entities WHERE {LIVE_FULL}) AS c ON c.id = json_extract(j.data, '$.purpose.card')
         WHERE j.status <> 'settled' AND NOT json_extract(j.data, '$.stop_requested')
           AND (json_extract(j.data, '$.purpose.purpose') = 'train-run'
                   AND NOT COALESCE(json_extract(j.data, '$.purpose.apart'), 0)
               OR json_extract(j.data, '$.purpose.purpose') = 'candidate'
                   AND json_extract(j.data, '$.purpose.retry') IS NOT NULL)
           AND json_extract(c.data, '$.landing.step') = 'test'
           AND json_extract(c.data, '$.landing.clone') = json_extract(j.data, '$.purpose.clone')"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    for (job, card, purpose) in rows.collect::<rusqlite::Result<Vec<(String, String, String)>>>()? {
        let mut run = run_of(&serde_json::from_str(&purpose)?);
        let clone = run["clone"].as_i64().unwrap_or_default().saturating_add(1);
        run["clone"] = json!(clone);
        let run: Purpose = serde_json::from_value(run)?;
        tx.execute("UPDATE jobs SET data = json_set(data, '$.stop_requested', json('true')) WHERE id = ?1", [&job])?;
        tx.execute(
            "UPDATE entities SET data = json_set(data, '$.landing.clone', ?2, '$.gates.slot_wait', json(?3))
             WHERE kind = 'card' AND id = ?1",
            params![card, clone, serde_json::to_string(&run)?],
        )?;
    }
    Ok(())
}

// A candidate made again for a run waits for a slot; a held one stays held.
fn unhold_candidates(tx: &Transaction<'_>) -> Result<()> {
    let owed = "SELECT id, data FROM entities WHERE kind = 'owed-work'
                    AND json_extract(data, '$.purpose') = 'candidate' AND json_extract(data, '$.retry') IS NOT NULL";
    for (id, data) in pairs(tx, owed)? {
        let run: Purpose = serde_json::from_value(run_of(&serde_json::from_str(&data)?))?;
        super::drop_entity(tx, "owed-work", &id)?;
        if let Purpose::TrainRun { card, clone, .. } = &run {
            tx.execute(
                &format!(
                    "UPDATE entities SET data = json_set(data, '$.gates.slot_wait', json(?2))
                     WHERE {LIVE_FULL} AND id = ?1
                       AND json_extract(data, '$.landing.step') = 'test'
                       AND json_extract(data, '$.landing.clone') = ?3"
                ),
                params![card.as_str(), serde_json::to_string(&run)?, clone],
            )?;
        }
    }
    let held = "SELECT id, json_extract(data, '$.failed_job') FROM entities WHERE kind = 'card'
                    AND json_extract(data, '$.failed_job.purpose') = 'candidate'
                    AND json_extract(data, '$.failed_job.retry') IS NOT NULL";
    for (id, data) in pairs(tx, held)? {
        let run = run_of(&serde_json::from_str(&data)?);
        tx.execute(
            "UPDATE entities SET data = json_set(data, '$.failed_job', json(?2)) WHERE kind = 'card' AND id = ?1",
            params![id, run.to_string()],
        )?;
    }
    Ok(())
}

fn pairs(tx: &Transaction<'_>, sql: &str) -> rusqlite::Result<Vec<(String, String)>> {
    tx.prepare(sql)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
}

// The run that a stored purpose stands for: itself, or the one that a candidate made again was for.
fn run_of(stored: &Value) -> Value {
    let Some(retry) = stored.get("retry") else { return stored.clone() };
    json!({"purpose": "train-run", "card": stored["card"], "commit": stored["head"], "on": stored["on"],
           "clone": stored["clone"], "checks": retry["checks"], "test": retry["test"]})
}

#[cfg(test)]
mod tests {
    use mork_core::state::{Change, State};
    use mork_types::ask::Ask;
    use mork_types::card::{Card, Landing, Mode, Stage};
    use mork_types::lease::Lease;
    use mork_types::state::{Job, Settlement};
    use mork_types::work::Purpose;
    use rusqlite::{Connection, params};
    use serde_json::{Value, json};

    use super::super::{Store, schema, upgrade};

    const IMAGE: &str = "image-a";

    fn candidate(clone: i64, pass: bool) -> Value {
        let by = json!({"plain": true, "command": "check", "image": IMAGE});
        json!({"step": "test", "at": 1, "on": "base", "clone": clone, "commit": "head", "tree": "tree", "checked": pass,
               "pass": pass.then(|| json!({"commit": "head", "base": "base", "by": by}))})
    }

    fn check(card: &str) -> Value {
        json!({"purpose": "check", "card": card, "head": "head", "fork": "base"})
    }

    fn train(card: &str, clone: i64, test: Option<&str>) -> Value {
        json!({"purpose": "train-run", "card": card, "commit": "head", "on": "base", "clone": clone,
               "checks": test.is_none(), "test": test})
    }

    fn remade(card: &str, clone: i64) -> Value {
        json!({"purpose": "candidate", "card": card, "head": "head", "on": "base", "pushed": null, "clone": clone,
               "retry": {"checks": true, "test": null}})
    }

    // Rows are written by this build's own writer, then given what version 98 stored in them.
    struct Old(Store);

    impl Old {
        fn new() -> Self {
            let conn = Connection::open_in_memory().unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            schema::create(&tx).unwrap();
            tx.commit().unwrap();
            Self(Store { conn, path: ":memory:".into(), version: 98 })
        }

        fn set(&self, table: &str, id: &str, path: &str, value: &Value) {
            let sql = format!("UPDATE {table} SET data = json_set(data, ?2, json(?3)) WHERE id = ?1");
            assert_eq!(self.0.conn.execute(&sql, params![id, path, value.to_string()]).unwrap(), 1);
        }

        fn card(&mut self, id: &str, stage: Stage, landing: Value, set: &[(&str, Value)]) {
            let mut card = Card::new(id.into(), "app", "Title", Mode::Full, 1, 1);
            (card.stage, card.head, card.contained) = (stage, Some("head".into()), true);
            card.landing = serde_json::from_value(landing).unwrap();
            self.0.commit(&[Change::PutCard(Box::new(card))], &[], 1).unwrap();
            for (path, value) in set {
                self.set("entities", id, path, value);
            }
        }

        fn job(&mut self, id: &str, purpose: &Value, settled: bool) {
            let status = if settled { "settled" } else { "running" };
            let job: Job = serde_json::from_value(json!({
                "id": id, "kind": "check", "owner": "app/work", "status": status,
                "settled": settled.then_some(Settlement::Applied), "settled_ms": settled.then_some(2),
                "spec": {"id": id, "kind": "check", "owner": "app/work", "format": 1, "argv": [], "cwd": "", "env": {},
                         "mork_bin": "", "created_ms": 1, "container": {"name": "c", "env": {}, "cwd": null}},
                "stdin": "", "io_files": {}, "io_copies": {}, "stop_requested": false, "limits_at": 0
            }))
            .unwrap();
            self.0.commit(&[Change::PutJob(Box::new(job))], &[], 1).unwrap();
            self.set("jobs", id, "$.purpose", purpose);
        }

        fn owe(&self, work: &Value) {
            let sql = "INSERT INTO entities (kind, id, data) VALUES ('owed-work', ?1, ?1)";
            self.0.conn.execute(sql, [work.to_string()]).unwrap();
        }

        fn lease(&mut self, card: &str) {
            let lease: Lease = serde_json::from_value(json!({"id": card, "project": "app", "card": card,
                                                             "holder": "engine"}))
            .unwrap();
            self.0.commit(&[Change::PutLease(lease)], &[], 1).unwrap();
            self.0
                .conn
                .execute("UPDATE entities SET data = json_set(data, '$.kind', 'checks') WHERE kind = 'lease'", [])
                .unwrap();
        }

        fn upgraded(self) -> State {
            let tx = self.0.conn.unchecked_transaction().unwrap();
            upgrade::run(&tx, 98, "test").unwrap();
            tx.commit().unwrap();
            self.0.load().unwrap()
        }
    }

    fn owed<'a>(s: &'a State, card: &str) -> Vec<&'a Purpose> {
        let mine = s.owed_work.iter().filter(|(_, w)| w.card().is_some_and(|c| c.as_str() == card));
        mine.inspect(|(key, w)| assert_eq!(**key, w.key())).map(|(_, w)| w).collect()
    }

    #[test]
    fn a_card_at_its_checks_goes_on_to_its_verification() {
        let mut old = Old::new();
        let at = |gates: &str, v: Value| vec![(["$.gates.", gates].concat(), v)];
        for (id, set) in [
            ("running", at("checking", json!("head"))),
            ("owed", at("checking", json!("head"))),
            ("waiting", at("slot_wait", check("waiting"))),
            ("held", at("checks_waiting", json!("head"))),
        ] {
            let set: Vec<(&str, Value)> = set.iter().map(|(p, v)| (p.as_str(), v.clone())).collect();
            old.card(id, Stage::Checks, json!(null), &set);
        }
        let stopped = [("$.gates.checks_waiting", json!("head")), ("$.paused", json!(true))];
        old.card("stopped", Stage::Build, json!(null), &stopped);
        old.card("building", Stage::Build, json!(null), &[]);
        old.job("run", &check("running"), false);
        old.job("past", &check("building"), true);
        old.owe(&check("owed"));
        old.lease("running");
        old.lease("owed");
        let ask: Ask = serde_json::from_value(json!({
            "id": "ask", "place": "held", "card": "held", "agent": null, "kind": "checks", "color": "red",
            "text": "the checks can't be trusted", "detail": "", "open": true, "raised_ms": 1, "action": null,
            "notice": false, "answered_ms": null
        }))
        .unwrap();
        old.0.commit(&[Change::PutAsk(ask)], &[], 1).unwrap();

        let s = old.upgraded();
        for id in ["running", "owed", "waiting", "held", "stopped"] {
            let c = &s.cards[id];
            assert!(c.stage == Stage::Merging && matches!(c.landing, Some(Landing::Queued { .. })), "{id}");
            assert!(c.gates.passed == c.head && c.gates.slot_wait.is_none() && owed(&s, id).is_empty(), "{id}");
        }
        assert!(s.cards["stopped"].paused && s.cards["building"].stage == Stage::Build);
        assert!(!s.asks["ask"].open);
        let stopping = |id: &str| (s.jobs[id].stop_requested, s.jobs[id].purpose.clone());
        let run = |card: &str| Some(serde_json::from_value::<Purpose>(train(card, 0, None)).unwrap());
        assert_eq!(stopping("run"), (true, run("running")));
        // The check that is being stopped still holds its slot; nothing is left to free the other's.
        assert_eq!(s.leases.keys().collect::<Vec<_>>(), ["running"]);
    }

    #[test]
    fn a_run_in_the_builders_container_goes_on_in_one_of_its_own() {
        let mut old = Old::new();
        for (id, clone, pass) in [("suite", 5, true), ("made-again", 6, false), ("apart", 7, true), ("old", 8, false)] {
            old.card(id, Stage::Merging, candidate(clone, pass), &[]);
        }
        old.card("held", Stage::Merging, candidate(9, false), &[("$.failed_job", remade("held", 9))]);
        old.card("owed", Stage::Merging, candidate(10, false), &[]);
        old.job("suite-run", &train("suite", 5, Some("suite")), false);
        old.job("again-run", &remade("made-again", 6), false);
        let mut apart = train("apart", 7, None);
        apart["apart"] = json!(true);
        old.job("apart-run", &apart, false);
        old.owe(&apart);
        // A candidate given up since: its job ends for nobody.
        old.job("old-run", &train("old", 3, None), false);
        old.owe(&remade("owed", 10));

        let s = old.upgraded();
        let run = |card: &str, clone: i64, test: Option<&str>| {
            serde_json::from_value::<Purpose>(train(card, clone, test)).unwrap()
        };
        let landing = |id: &str| match &s.cards[id].landing {
            Some(Landing::Test(k)) => (k.clone, k.image.as_deref()),
            other => panic!("{id}: {other:?}"),
        };
        assert_eq!(s.cards["suite"].gates.slot_wait.as_ref(), Some(&run("suite", 6, Some("suite"))));
        assert!(owed(&s, "suite").is_empty());
        assert_eq!((landing("suite"), s.jobs["suite-run"].stop_requested), ((6, Some(IMAGE)), true));
        assert_eq!(s.cards["made-again"].gates.slot_wait.as_ref(), Some(&run("made-again", 7, None)));
        assert!(owed(&s, "made-again").is_empty());
        assert_eq!((landing("made-again"), s.jobs["again-run"].stop_requested), ((7, None), true));
        assert_eq!(owed(&s, "apart"), [&run("apart", 7, None)]);
        assert_eq!((landing("apart"), s.jobs["apart-run"].stop_requested), ((7, Some(IMAGE)), false));
        assert!(owed(&s, "old").is_empty() && !s.jobs["old-run"].stop_requested);
        assert_eq!((s.cards["held"].failed_job.as_ref(), landing("held")), (Some(&run("held", 9, None)), (9, None)));
        assert!(owed(&s, "held").is_empty());
        assert_eq!(s.cards["owed"].gates.slot_wait.as_ref(), Some(&run("owed", 10, None)));
        assert!(owed(&s, "owed").is_empty());
    }
}
