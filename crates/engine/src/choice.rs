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
        let vibe_status = mork_types::usage::VibePoolStatus::default();
        let ctx = Ctx {
            now,
            config: &cfg,
            unavailable_ports: &ports,
            claude_accounts: &accounts,
            vibe_status: &vibe_status,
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
        use mork_types::usage::{Account, ClaudeAccountStatus, Limit, VibePoolStatus};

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
        let vibe_status = VibePoolStatus::default();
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
                    vibe_status: &vibe_status,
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
            vibe_status: &vibe_status,
            reservation_costs: None,
            scores: &scores,
            faults: false,
            skip_stall_nudges: true,
        };
        let picked = choose(&state, ctx, &builder, Why::Start, None).unwrap();
        assert!(!matches!(picked.choice.model.as_str(), "claude-opus-5-6" | "claude-sonnet-5-6"));
    }

    #[test]
    fn shipped_table_includes_twelve_vibe_rows_and_selects_competitively() {
        use std::collections::{BTreeMap, BTreeSet};

        use mork_core::agents::choice::{Why, choose};
        use mork_core::decide::Ctx;
        use mork_core::messages::places::Who;
        use mork_core::state::State;
        use mork_types::choice::Difficulty;
        use mork_types::config::MISTRAL_5_FLASH;
        use mork_types::reply::Role;
        use mork_types::usage::{Account, Limit, VibeIdentity, VibePoolStatus};

        let raw: serde_json::Value = serde_json::from_str(super::SHIPPED).unwrap();
        let rows = raw["scores"].as_array().unwrap();
        assert_eq!(rows.len(), 849);
        assert_eq!(rows.iter().filter(|r| r["cli"] != "vibe").count(), 837);
        let vibe_rows: BTreeMap<&str, &serde_json::Value> =
            rows.iter().filter(|r| r["cli"] == "vibe").map(|r| (r["seat"].as_str().unwrap(), r)).collect();
        assert_eq!(vibe_rows.len(), 12);
        let expected = [
            ("builder.backend", 1173.0, 0.67),
            ("builder.data", 1173.0, 0.67),
            ("researcher.code", 1173.0, 0.67),
            ("reviewer.correctness", 1173.0, 0.67),
            ("reviewer.design", 1173.0, 0.67),
            ("reviewer.integrity", 1173.0, 0.67),
            ("reviewer.performance", 1173.0, 0.67),
            ("builder.reasoning", 1087.0, 0.23),
            ("review-foreman", 1087.0, 0.23),
            ("builder.ui", 1674.0, 0.29),
            ("builder.text", 1130.0, 0.29),
            ("researcher.web", 1087.0, 0.23),
        ];
        for (seat, elo, price) in expected {
            let row = vibe_rows[seat];
            assert_eq!(row["cli"], "vibe");
            assert_eq!(row["model"], MISTRAL_5_FLASH);
            assert_eq!(row["effort"], "max");
            assert_eq!(row["elo"].as_f64(), Some(elo));
            assert_eq!(row["price"].as_f64(), Some(price));
        }

        // Fixed difficulties, caps, and demand anchors stay intact.
        let scores = super::shipped().unwrap();
        assert_eq!(scores.fixed(Unrated::Pulse).map(|r| r.value()), Some(2.5));
        assert_eq!(scores.fixed(Unrated::DeepSweep).map(|r| r.value()), Some(3.5));
        assert_eq!(scores.fixed(Unrated::Dream).map(|r| r.value()), Some(2.5));
        assert_eq!(scores.fixed(Unrated::PrReview).map(|r| r.value()), Some(3.0));
        assert_eq!(scores.cap("reviewer", Some(Topic::Performance)).map(|r| r.value()), Some(3.9));
        let now = 1_800_000_000_000_i64;
        let reset = now + 15 * 86_400_000;
        let id = VibeIdentity { account_id: "a1".into(), organization_id: "o1".into(), workspace_id: "w1".into() };
        let mut state = State::default();
        let lim = Limit {
            cli: Cli::Vibe,
            account: Some(Account { id: id.key(), plan: "pro".into() }),
            bucket: "account".into(),
            window: "month".into(),
            percent: Some(20),
            resets_at: Some(reset / 1000),
            reached: false,
            seen_ms: now,
        };
        state.limits.insert(lim.key(), lim);
        let budget = |amount, currency: Option<&str>| mork_types::usage::VibeBudget {
            amount,
            currency: currency.map(str::to_owned),
            reset_ms: reset,
            seen_ms: now,
        };
        let ready = VibePoolStatus::ready_with(id.clone(), "stamp-1", budget(300.0, Some("USD")));
        let missing_currency = VibePoolStatus::ready_with(id.clone(), "stamp-1", budget(300.0, None));
        let dear = VibePoolStatus::ready_with(id, "stamp-1", budget(0.2, Some("USD")));
        let (ports, accounts) = (BTreeSet::new(), BTreeMap::new());
        let mut builder = mork_core::post::new_agent(&Who {
            key: "f-1/builder".into(),
            seat: "builder".into(),
            role: Role::Builder,
            place: "f-1".into(),
        });
        builder.difficulty = Some(Difficulty::Topics(BTreeMap::from([(Topic::Ui, Rating::of_tenths(30).unwrap())])));

        // Missing currency excludes Vibe even with old points_per_dollar; monthly alone with USD 300 wins builder.ui.
        let legacy_cfg = crate::config::parse(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n[pools.vibe]\nmonthly = 15\npoints_per_dollar = 0.30\n",
        )
        .unwrap();
        let ctx_missing = Ctx {
            now,
            config: &legacy_cfg,
            unavailable_ports: &ports,
            claude_accounts: &accounts,
            vibe_status: &missing_currency,
            reservation_costs: None,
            scores: &scores,
            faults: false,
            skip_stall_nudges: true,
        };
        let err = choose(&state, ctx_missing, &builder, Why::Start, None).err().unwrap();
        assert!(err.contains("Vibe billing currency is missing"), "{err}");

        let monthly_only =
            crate::config::parse("[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n[pools.vibe]\nmonthly = 15\n")
                .unwrap();
        let ctx_ready = Ctx { config: &monthly_only, vibe_status: &ready, ..ctx_missing };
        let picked = choose(&state, ctx_ready, &builder, Why::Start, None).unwrap();
        assert_eq!(
            (picked.choice.cli, picked.choice.model.as_str(), picked.choice.effort),
            (Cli::Vibe, MISTRAL_5_FLASH, Effort::Max)
        );

        // Tiny allowance yields a 500 pts/USD rate making Vibe uncompetitive; PaygBlocked excludes it even when cheap.
        let with_codex = crate::config::parse(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n[pools.vibe]\nmonthly = 15\n[pools.codex]\nmonthly = 200\n",
        )
        .unwrap();
        let mut state_both = state.clone();
        let codex = Limit {
            cli: Cli::Codex,
            account: None,
            bucket: "account".into(),
            window: "week".into(),
            percent: Some(20),
            resets_at: Some((now + 4 * 86_400_000) / 1000),
            reached: false,
            seen_ms: now,
        };
        state_both.limits.insert(codex.key(), codex);
        let ctx_dear = Ctx { config: &with_codex, vibe_status: &dear, ..ctx_ready };
        assert_ne!(choose(&state_both, ctx_dear, &builder, Why::Start, None).unwrap().choice.cli, Cli::Vibe);
        let payg = VibePoolStatus { auth: mork_types::usage::VibeAuth::PaygBlocked, ..ready.clone() };
        let ctx_payg = Ctx { vibe_status: &payg, ..ctx_ready };
        assert!(choose(&state, ctx_payg, &builder, Why::Start, None).is_err());
    }

    #[test]
    fn shipped_table_coverage_cold_starts_and_cross_cli_parity() {
        use std::collections::{BTreeMap, BTreeSet};

        use mork_types::config::{MISTRAL_5_0_FLASH, MISTRAL_5_FLASH, bench};

        let raw: serde_json::Value = serde_json::from_str(super::SHIPPED).unwrap();
        let rows = raw["scores"].as_array().unwrap();
        assert_eq!(rows.len(), 849);

        let expected_seats = [
            "builder.reasoning",
            "review-foreman",
            "builder.ui",
            "builder.backend",
            "builder.data",
            "builder.text",
            "researcher.code",
            "researcher.web",
            "reviewer.correctness",
            "reviewer.design",
            "reviewer.integrity",
            "reviewer.performance",
        ];
        let mut seat_order = Vec::<&str>::new();
        let mut prev_elo = None::<f64>;
        let mut models = BTreeSet::<&str>::new();
        let mut model_efforts = BTreeSet::<(&str, &str)>::new();
        let mut cli_model_efforts = BTreeSet::<(&str, &str, &str)>::new();
        let mut by_cli = BTreeMap::<(&str, &str, &str), BTreeMap<&str, f64>>::new();
        let mut text_elos = BTreeMap::<(&str, &str), f64>::new();
        for row in rows {
            let seat = row["seat"].as_str().unwrap();
            let cli = row["cli"].as_str().unwrap();
            let model = row["model"].as_str().unwrap();
            let effort = row["effort"].as_str().unwrap();
            let elo = row["elo"].as_f64().unwrap();
            if seat_order.last().copied() != Some(seat) {
                assert!(!seat_order.contains(&seat), "non-contiguous seat block: {seat}");
                seat_order.push(seat);
                prev_elo = None;
            }
            if let Some(prev) = prev_elo {
                assert!(prev >= elo, "{seat}: {prev} < {elo}");
            }
            prev_elo = Some(elo);
            models.insert(model);
            model_efforts.insert((model, effort));
            cli_model_efforts.insert((cli, model, effort));
            if matches!(model, "claude-opus-5-5" | "claude-sonnet-5-5") {
                by_cli.entry((seat, model, effort)).or_default().insert(cli, elo);
            }
            if seat == "builder.text" {
                text_elos.insert((model, effort), elo);
            }
        }
        assert_eq!(seat_order, expected_seats);
        assert_eq!((models.len(), model_efforts.len(), cli_model_efforts.len()), (16, 68, 74));

        // All 68 scored pairs return Some(G) matching builder.text Elos; all unscored slots return None.
        let mut scored_priors = 0usize;
        for &model in &models {
            for effort in Effort::ALL {
                match bench::benchmark(model, effort) {
                    Some(g) => {
                        scored_priors += 1;
                        assert!(model_efforts.contains(&(model, effort.as_str())), "extra prior {model} {effort:?}");
                        let expected_elo = (939.077_517_f64 + 5.996_185_f64 * g + 0.5).floor();
                        assert_eq!(text_elos[&(model, effort.as_str())], expected_elo, "{model} {effort:?}");
                    }
                    None => assert!(!model_efforts.contains(&(model, effort.as_str())), "missing {model} {effort:?}"),
                }
            }
        }
        assert_eq!(scored_priors, 68);
        assert_eq!(bench::benchmark("gpt-6-luna", Effort::Low), Some(8.20));
        assert_eq!(bench::benchmark("gpt-6-luna", Effort::Max), Some(20.19));
        for effort in [Effort::Medium, Effort::High, Effort::Xhigh] {
            assert_eq!(bench::benchmark("gpt-6-luna", effort), None);
        }
        assert_eq!(bench::benchmark(MISTRAL_5_FLASH, Effort::Max), Some(31.83));
        for effort in [Effort::Low, Effort::Medium, Effort::High, Effort::Xhigh] {
            assert_eq!(bench::benchmark(MISTRAL_5_FLASH, effort), None);
        }
        assert_eq!(bench::benchmark(MISTRAL_5_0_FLASH, Effort::Max), None);
        assert_eq!(bench::benchmark("unknown-model", Effort::High), None);

        // Claude and agy share exact Elos on every overlapping model/effort across all 12 seats.
        let shared: Vec<_> = by_cli.into_iter().filter(|(_, m)| m.len() > 1).collect();
        assert_eq!(shared.len(), 72);
        for (key, elos) in shared {
            assert_eq!(elos["claude"], elos["agy"], "{key:?}");
        }
    }

    #[test]
    fn shipped_table_reviewer_correctness_51_prefers_opus_56_and_falls_back_when_closed() {
        use std::collections::{BTreeMap, BTreeSet};

        use mork_core::agents::choice::{Why, choose};
        use mork_core::decide::Ctx;
        use mork_core::messages::places::Who;
        use mork_core::state::State;
        use mork_types::CardId;
        use mork_types::card::{Card, Mode, Stage};
        use mork_types::choice::Difficulty;
        use mork_types::reply::Role;
        use mork_types::review::Review;
        use mork_types::usage::{Account, ClaudeAccountStatus, Limit, VibePoolStatus};

        let scores = super::shipped().unwrap();
        let claude_only = crate::config::parse(concat!(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n",
            "[pools.max]\ncli = \"claude\"\nmonthly = 200\n",
            "points_per_dollar = 0.24\nfable_points_per_dollar = 0.68\n",
        ))
        .unwrap();
        let with_codex = crate::config::parse(concat!(
            "[mork]\nproject = \"f\"\n[git]\nauthor = \"A <a@b>\"\n",
            "[pools.max]\ncli = \"claude\"\nmonthly = 200\n",
            "points_per_dollar = 0.24\nfable_points_per_dollar = 0.68\n",
            "[pools.codex]\nmonthly = 200\n",
        ))
        .unwrap();
        let now = 1_800_000_000_000;
        let five_h = Some(now / 1000 + 4 * 3600);
        let max_acc = Account { id: "max".into(), plan: "max".into() };
        let mut state = State::default();
        // Omit Claude weekly/fable rows so neutral_week gives Week::Fresh (factor 1.0); keep Codex open for fallback.
        for (cli, account, window, resets_at) in [
            (Cli::Claude, Some(max_acc), "5h", five_h),
            (Cli::Codex, None, "week", Some(now / 1000 + 3 * 86_400)),
            (Cli::Codex, None, "5h", five_h),
        ] {
            let lim = Limit {
                cli,
                account,
                bucket: "account".into(),
                window: window.into(),
                percent: Some(0),
                resets_at,
                reached: false,
                seen_ms: now,
            };
            state.limits.insert(lim.key(), lim);
        }
        state.cards.insert(
            CardId::new("f-1"),
            Card {
                id: CardId::new("f-1"),
                project: "f".into(),
                mode: Mode::Full,
                stage: Stage::Merging,
                ..Card::default()
            },
        );
        state.cards.insert(
            CardId::new("r-1"),
            Card {
                id: CardId::new("r-1"),
                project: "f".into(),
                mode: Mode::Review,
                stage: Stage::Review,
                review: Some(Box::new(Review { of: Some(CardId::new("f-1")), ..Review::default() })),
                ..Card::default()
            },
        );
        let mut builder = mork_core::post::new_agent(&Who {
            key: "f-1/builder".into(),
            seat: "builder".into(),
            role: Role::Builder,
            place: "f-1".into(),
        });
        builder.makers.insert("anthropic".into());
        state.agents.insert(builder.key.clone(), builder);
        let mut reviewer = mork_core::post::new_agent(&Who {
            key: "r-1/reviewer-1".into(),
            seat: "reviewer".into(),
            role: Role::Reviewer,
            place: "r-1".into(),
        });
        reviewer.difficulty =
            Some(Difficulty::Topics(BTreeMap::from([(Topic::Correctness, Rating::of_tenths(51).unwrap())])));
        let (ports, accounts) =
            (BTreeSet::new(), BTreeMap::from([("max".into(), ClaudeAccountStatus::ready_with("stamp"))]));
        let vibe_status = VibePoolStatus::default();
        let ctx = Ctx {
            now,
            config: &claude_only,
            unavailable_ports: &ports,
            claude_accounts: &accounts,
            vibe_status: &vibe_status,
            reservation_costs: None,
            scores: &scores,
            faults: false,
            skip_stall_nudges: true,
        };
        let picked = choose(&state, ctx, &reviewer, Why::Start, None).unwrap();
        assert_eq!(
            (picked.choice.cli, picked.choice.model.as_str(), picked.choice.effort),
            (Cli::Claude, "claude-opus-5-6", Effort::Xhigh)
        );
        let cands = picked.record["candidates"].as_array().unwrap();
        let opus = cands.iter().find(|c| c["model"] == "claude-opus-5-6" && c["effort"] == "xhigh").unwrap();
        let fable = cands.iter().find(|c| c["model"] == "claude-fable-5-2" && c["effort"] == "medium").unwrap();
        assert_eq!((opus["penalty"].as_f64(), opus["factor"].as_f64()), (Some(35.0), Some(1.0)));
        assert_eq!((fable["penalty"].as_f64(), fable["factor"].as_f64()), (Some(35.0), Some(1.0)));
        assert!((opus["score"].as_f64().unwrap() - 1304.67).abs() < 0.01);
        assert!(opus["score"].as_f64().unwrap() > fable["score"].as_f64().unwrap());

        // With no Anthropic penalty, Claude wins with Codex open; closing Claude's 5h window forces Codex fallback.
        state.agents.get_mut("f-1/builder").unwrap().makers.clear();
        let ctx_fallback = Ctx { config: &with_codex, ..ctx };
        let open_pick = choose(&state, ctx_fallback, &reviewer, Why::Start, None).unwrap();
        assert_eq!(
            (open_pick.choice.cli, open_pick.choice.model.as_str(), open_pick.choice.effort),
            (Cli::Claude, "claude-opus-5-6", Effort::Xhigh)
        );
        for lim in state.limits.values_mut().filter(|l| l.cli == Cli::Claude && l.window == "5h") {
            lim.reached = true;
        }
        let fallback = choose(&state, ctx_fallback, &reviewer, Why::PoolClosed, None).unwrap();
        assert_eq!(fallback.choice.cli, Cli::Codex);
    }
}
