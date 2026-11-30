//! The score table the engine chooses seats' models and efforts from, shipped in Mork's code (fac-835).

use mork_types::choice::Scores;

const SHIPPED: &str = include_str!("choice/scores.json");

/// The shipped table, read at startup: an error stops it.
pub fn shipped() -> Result<Scores, String> {
    Scores::parse(SHIPPED).map_err(|e| format!("the shipped score table: {e}"))
}

#[cfg(test)]
mod tests {
    // why: test code: a failed unwrap is the test failing.
    #![allow(clippy::unwrap_used)]

    use mork_types::choice::{Rating, Topic, Unrated};
    use mork_types::config::{Cli, Effort};

    #[test]
    fn the_shipped_table_parses_with_its_fixed_kinds_and_rows() {
        let scores = super::shipped().unwrap();
        for kind in Unrated::ALL {
            assert!(scores.fixed(kind).is_some(), "{}", kind.as_str());
        }
        assert!(scores.rows("foreman", None).count() > 0);
        assert!(scores.rows("builder", Some(Topic::Backend)).count() > 0);
        assert!(scores.demand("builder", Some(Topic::Ui), Rating::of_tenths(35).unwrap()) > 0.0);
    }

    #[test]
    fn a_repeated_row_and_a_wrong_seat_key_are_refused() {
        let row =
            r#"{"seat": "builder.ui", "cli": "codex", "model": "gpt-6.2-sol", "effort": "high", "elo": 1, "price": 1}"#;
        let fixed = r#""fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0}"#;
        let table =
            |rows: &str| format!(r#"{{"demand": {{"default": [5, 4, 3, 2, 1]}}, {fixed}, "scores": [{rows}]}}"#);
        let scores = mork_types::choice::Scores::parse(&table(row)).unwrap();
        let (key, first) = scores.rows("builder", Some(Topic::Ui)).next().unwrap();
        assert_eq!((key.cli, key.effort, first.index), (Cli::Codex, Effort::High, 0));
        let twice = mork_types::choice::Scores::parse(&table(&format!("{row}, {row}"))).unwrap_err();
        assert!(twice.contains("score 1 repeats builder.ui codex gpt-6.2-sol high"), "{twice}");
        let bare = mork_types::choice::Scores::parse(&table(&row.replace("builder.ui", "builder"))).unwrap_err();
        assert!(bare.contains("`builder` isn't a seat key"), "{bare}");
    }
}
