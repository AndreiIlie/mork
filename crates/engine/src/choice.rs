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

    fn agy_limit(bucket: &str, window: &str, resets_at: Option<i64>, now: i64) -> mork_types::usage::Limit {
        mork_types::usage::Limit {
            cli: Cli::Agy,
            account: None,
            bucket: bucket.into(),
            window: window.into(),
            percent: Some(0),
            resets_at,
            reached: false,
            seen_ms: now,
        }
    }

    #[test]
    fn shipped_table_picks_gemini_helium_and_shares_agy_gemini_quota_without_3p() {
        use std::collections::{BTreeMap, BTreeSet};

        use mork_core::agents::choice::{Why, choose};
        use mork_core::agents::pools::{Reservations, quote};
        use mork_core::decide::Ctx;
        use mork_core::messages::places::Who;
        use mork_core::state::State;
        use mork_types::choice::Difficulty;
        use mork_types::config::OPUS;
        use mork_types::reply::Role;

        let scores = super::shipped().unwrap();
        let cfg = crate::config::parse(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n[pools.\"agy gemini\"]\nmonthly = 20\n[pools.\"agy 3p\"]\nmonthly = 20\n",
        )
        .unwrap();
        let now = 1_800_000_000_000;
        let five_h = Some(now / 1000 + 4 * 3600);
        let mut state = State::default();
        for (bucket, window, resets) in
            [("account", "week", None), ("account", "5h", five_h), ("3p", "week", None), ("3p", "5h", five_h)]
        {
            let lim = agy_limit(bucket, window, resets, now);
            state.limits.insert(lim.key(), lim);
        }
        let (ports, accounts) = (BTreeSet::new(), BTreeMap::new());
        let ctx = Ctx {
            now,
            config: &cfg,
            unavailable_ports: &ports,
            claude_accounts: &accounts,
            reservation_costs: None,
            scores: &scores,
            faults: false,
            skip_stall_nudges: true,
        };

        let mut builder = mork_core::post::new_agent(&Who {
            key: "f-1/builder".into(),
            seat: "builder".into(),
            role: Role::Builder,
            place: "f-1".into(),
        });
        builder.difficulty =
            Some(Difficulty::Topics(BTreeMap::from([(Topic::Backend, Rating::of_tenths(20).unwrap())])));
        let picked = choose(&state, ctx, &builder, Why::Start, None).unwrap();
        assert_eq!(
            (picked.choice.cli, picked.choice.model.as_str(), picked.choice.effort),
            (Cli::Agy, "gemini-helium", Effort::Xhigh)
        );

        // Reservations on gemini-helium affect gemini-4-neon identically and leave agy 3p untouched.
        let empty = Reservations::default();
        let neon_before = quote(&state, ctx, None, Cli::Agy, "gemini-4-neon", &empty, None);
        let p3_before = quote(&state, ctx, None, Cli::Agy, OPUS, &empty, None);
        let held =
            Reservations(BTreeMap::from([("f-2/builder".into(), (Cli::Agy, None, "gemini-helium".into(), 150.0))]));
        let neon_after = quote(&state, ctx, None, Cli::Agy, "gemini-4-neon", &held, None);
        let helium_after = quote(&state, ctx, None, Cli::Agy, "gemini-helium", &held, None);
        let p3_after = quote(&state, ctx, None, Cli::Agy, OPUS, &held, None);
        assert!(neon_after.spare < neon_before.spare && neon_after.spare == helium_after.spare);
        assert_eq!((p3_after.spare, p3_after.factor), (p3_before.spare, p3_before.factor));

        // Closing the shared agy gemini bucket closes Helium while agy 3p stays open.
        state.limits.get_mut("agy/account/5h").unwrap().reached = true;
        assert!(!quote(&state, ctx, None, Cli::Agy, "gemini-helium", &empty, None).open);
        assert!(quote(&state, ctx, None, Cli::Agy, OPUS, &empty, None).open);
        let fallback = choose(&state, ctx, &builder, Why::PoolClosed, None).unwrap();
        assert_ne!(fallback.choice.model, "gemini-helium");
    }

    #[test]
    fn shipped_table_scores_and_chooses_claude_56_across_all_efforts() {
        use std::collections::{BTreeMap, BTreeSet};

        use mork_core::agents::choice::{Why, choose};
        use mork_core::decide::Ctx;
        use mork_core::messages::places::Who;
        use mork_core::state::State;
        use mork_types::choice::{Difficulty, Scores};
        use mork_types::reply::Role;
        use mork_types::usage::{Account, ClaudeAccountStatus, Limit};

        let raw: serde_json::Value = serde_json::from_str(super::SHIPPED).unwrap();
        let all_rows = raw["scores"].as_array().unwrap();
        let added: Vec<_> = all_rows
            .iter()
            .filter(|r| matches!(r["model"].as_str(), Some("claude-opus-5-6" | "claude-sonnet-5-6")))
            .collect();
        assert_eq!(added.len(), 120);
        let mut prev_by_seat = BTreeMap::<&str, f64>::new();
        for row in all_rows {
            let (seat, elo) = (row["seat"].as_str().unwrap(), row["elo"].as_f64().unwrap());
            if let Some(prev) = prev_by_seat.insert(seat, elo) {
                assert!(prev >= elo, "{seat}: {prev} < {elo}");
            }
        }

        let cfg = crate::config::parse(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n[pools.max]\ncli = \"claude\"\nmonthly = 200\n",
        )
        .unwrap();
        let now = 1_800_000_000_000;
        let mut state = State::default();
        for (window, resets) in [("week", Some(now / 1000 + 3 * 86_400)), ("5h", Some(now / 1000 + 4 * 3600))] {
            let lim = Limit {
                cli: Cli::Claude,
                account: Some(Account { id: "max".into(), plan: "max".into() }),
                bucket: "account".into(),
                window: window.into(),
                percent: Some(0),
                resets_at: resets,
                reached: false,
                seen_ms: now,
            };
            state.limits.insert(lim.key(), lim);
        }
        let (ports, accounts) =
            (BTreeSet::new(), BTreeMap::from([("max".into(), ClaudeAccountStatus::ready_with("stamp"))]));
        let mut builder = mork_core::post::new_agent(&Who {
            key: "f-1/builder".into(),
            seat: "builder".into(),
            role: Role::Builder,
            place: "f-1".into(),
        });
        builder.difficulty =
            Some(Difficulty::Topics(BTreeMap::from([(Topic::Backend, Rating::of_tenths(30).unwrap())])));

        // Each shipped 5.6 backend row is eligible and chosen on its own.
        for model in ["claude-opus-5-6", "claude-sonnet-5-6"] {
            for effort in Effort::ALL {
                let mut filtered = raw.clone();
                let keep: Vec<_> = all_rows
                    .iter()
                    .filter(|r| r["seat"] == "builder.backend" && r["model"] == model && r["effort"] == effort.as_str())
                    .cloned()
                    .collect();
                assert_eq!(keep.len(), 1, "{model} {effort:?}");
                filtered["scores"] = serde_json::Value::Array(keep);
                let scores = Scores::parse(&filtered.to_string()).unwrap();
                let ctx = Ctx {
                    now,
                    config: &cfg,
                    unavailable_ports: &ports,
                    claude_accounts: &accounts,
                    reservation_costs: None,
                    scores: &scores,
                    faults: false,
                    skip_stall_nudges: true,
                };
                let picked = choose(&state, ctx, &builder, Why::Start, None).unwrap();
                assert_eq!(
                    (picked.choice.cli, picked.choice.model.as_str(), picked.choice.effort),
                    (Cli::Claude, model, effort)
                );
            }
        }

        // Excluding both 5.6 models on the sole pool prevents choosing either from the full shipped table.
        let mut excl_cfg = cfg;
        excl_cfg.pools.get_mut("max").unwrap().exclude_models =
            Some(vec!["claude-opus-5-6".into(), "claude-sonnet-5-6".into()]);
        let scores = super::shipped().unwrap();
        let ctx = Ctx {
            now,
            config: &excl_cfg,
            unavailable_ports: &ports,
            claude_accounts: &accounts,
            reservation_costs: None,
            scores: &scores,
            faults: false,
            skip_stall_nudges: true,
        };
        let picked = choose(&state, ctx, &builder, Why::Start, None).unwrap();
        assert!(!matches!(picked.choice.model.as_str(), "claude-opus-5-6" | "claude-sonnet-5-6"));
    }
}
