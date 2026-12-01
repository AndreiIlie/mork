// The Arena's records (fac-836): its matches, kind `match`, and this install's own score rows, kind `score`.

use mork_core::state::{Change, State};
use mork_types::arena::{Match, Score};
use rusqlite::Transaction;

use super::{Result, put_entity};

pub fn load(s: &mut State, kind: &str, data: &str) -> Result<()> {
    if kind == "match" {
        let m: Match = serde_json::from_str(data)?;
        s.apply(&Change::PutMatch(Box::new(m)));
    } else {
        let score: Score = serde_json::from_str(data)?;
        s.apply(&Change::PutScore(score));
    }
    Ok(())
}

pub fn write(tx: &Transaction<'_>, c: &Change) -> Result<()> {
    if let Change::PutMatch(m) = c {
        put_entity(tx, "match", &m.id, &serde_json::to_string(m)?)?;
    } else if let Change::PutScore(score) = c {
        put_entity(tx, "score", &score.id(), &serde_json::to_string(score)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // why: test code: a failed unwrap is the test failing.
    #![allow(clippy::unwrap_used)]

    use mork_core::state::{Change, State};
    use mork_types::arena::{Judge, Judging, Match, Pair, Score, Side, Standing, Submission, Task};
    use mork_types::choice::{Rating, Topic};
    use rusqlite::Connection;

    #[test]
    fn a_match_and_an_own_score_row_load_as_they_were_written() {
        let mut db = Connection::open_in_memory().unwrap();
        let tx = db.transaction().unwrap();
        super::super::schema::create(&tx).unwrap();
        let pair = |words: &str| Pair::parse(words).unwrap();
        let task = Task {
            project: "web".into(),
            card: "web-1".into(),
            title: "Filter".into(),
            deliverable: 2,
            name: "Project filter".into(),
            topic: Topic::Ui,
            rating: Rating::of_tenths(35).unwrap(),
            start: "start1".into(),
            landed_ms: 5,
            tasks: vec!["Add it".into()],
        };
        let mut a = Side::new(pair("claude claude-opus-5-5 high"), Standing { elo: 1000.0, price: 1.0, matches: 0 });
        a.submission = Some(Submission {
            end: mork_types::arena::End::Built,
            head: Some("head1".into()),
            files: 1,
            added: 2,
            removed: 3,
            cost_micros: 1_250_000,
            cost_unknown: false,
            ms: 4,
        });
        let judge = Judge { pair: pair("codex gpt-6.2-sol high"), invited_ms: 6, state: Judging::Judging };
        let m = Match {
            id: "match-3".into(),
            task,
            started_ms: 1,
            a,
            b: Side::new(pair("codex gpt-6.2-sol xhigh"), Standing { elo: 1000.0, price: 1.0, matches: 0 }),
            judges: vec![judge],
            verdict: None,
            cancelled_ms: None,
        };
        let standing = Standing { elo: 1016.5, price: 1.75, matches: 1 };
        let score = Score::of(&pair("codex gpt-6.2-sol xhigh").key(Topic::Ui), standing);
        let changes = [Change::PutMatch(Box::new(m.clone())), Change::PutScore(score.clone())];
        for c in &changes {
            super::write(&tx, c).unwrap();
        }
        let mut loaded = State::default();
        let mut stmt = tx.prepare("SELECT kind, id, data FROM entities ORDER BY kind").unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?))).unwrap();
        let mut ids = Vec::new();
        for row in rows {
            let (kind, id, data): (String, String, String) = row.unwrap();
            super::load(&mut loaded, &kind, &data).unwrap();
            ids.push(format!("{kind} {id}"));
        }
        assert_eq!(ids, ["match match-3", "score builder.ui codex gpt-6.2-sol xhigh"]);
        assert_eq!(loaded.matches["match-3"], m);
        assert_eq!(loaded.scores[&score.key()], score);
    }
}
