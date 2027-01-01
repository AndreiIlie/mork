use super::*;
use mork_types::state::{AgentStatus, LoginAccount};
use mork_types::usage::{Account, ClaudeAuth, Limit};

fn claude_pool(e: &mut Engine, name: &str, auth: ClaudeAuth) {
    e.config.pools.insert(
        name.into(),
        PoolConfig { cli: Some(Cli::Claude), monthly: Some(1), points_per_dollar: Some(1.0), ..Default::default() },
    );
    e.accounts.insert(name.into(), ClaudeAccountStatus { auth, stamp: Some("s1".into()) });
}

fn week_limit(used: u32, reached: bool, seen_ms: i64) -> Limit {
    Limit {
        cli: Cli::Codex,
        account: None,
        bucket: "account".into(),
        window: "week".into(),
        percent: Some(used),
        resets_at: Some(400_000),
        reached,
        seen_ms,
    }
}

fn quota_engine(rows: &[(Cli, usize, f64, f64)]) -> Engine {
    let mut e = Engine::seat_engine();
    e.config.pools.clear();
    claude_pool(&mut e, "alpha", ClaudeAuth::Ready);
    claude_pool(&mut e, "beta", ClaudeAuth::Ready);
    e.config
        .pools
        .insert("codex".into(), PoolConfig { monthly: Some(1), points_per_dollar: Some(1.0), ..Default::default() });
    let scored: Vec<_> = rows
        .iter()
        .map(|&(cli, pos, elo, price)| {
            let (model, effort) = catalog_pair(cli, pos);
            json!({"seat": "researcher.code", "cli": cli, "model": model, "effort": effort, "elo": elo, "price": price})
        })
        .collect();
    e.scores = Scores::parse(
        &json!({"demand": {"default": [13, 13, 13, 13, 13]}, "fixed": {"pulse": 1, "deep-sweep": 1, "dream": 1, "pr-review": 1}, "scores": scored})
            .to_string(),
    )
    .unwrap();
    e.state.commit(&[Change::PutLimit(week_limit(0, false, e.now))]);
    e
}

fn standard_rows() -> [(Cli, usize, f64, f64); 2] {
    [(Cli::Claude, 0, 1100.0, 10.0), (Cli::Codex, 0, 1090.0, 10.0)]
}

fn spawn_r2(e: &mut Engine) -> Result<Choice, mork_types::protocol::ErrorBody> {
    let d = e.send(Event::Command {
        from: Sender::Agent(BUILDER.into()),
        cmd: Command::Spawn {
            card: CARD.into(),
            role: Role::Researcher,
            task: "TASK-Q".into(),
            difficulty: "code=2.0".into(),
            topic: None,
        },
    });
    d.answer.unwrap()?;
    e.container(CARD, "researcher-2", Some(BASE));
    let a = &e.state.agents[R2];
    Ok(a.pending.clone().or_else(|| a.choice.clone()).unwrap())
}

fn stance(e: &mut Engine, pool: &str, stance: &str) {
    e.operator(Command::Stance { pool: pool.into(), stance: stance.into(), until_reset: None });
}

fn reach(e: &mut Engine, acc: Option<&str>, reset: i64) {
    let l = Limit {
        cli: if acc.is_some() { Cli::Claude } else { Cli::Codex },
        account: acc.map(|a| Account { id: a.into(), plan: String::new() }),
        bucket: "account".into(),
        window: "week".into(),
        percent: Some(100),
        resets_at: Some(reset),
        reached: true,
        seen_ms: e.now,
    };
    e.send(Event::LimitsSeen { limits: vec![l], at: None, whole: None });
}

fn end_limit(e: &mut Engine, id: JobId, reset: i64) {
    let session = SessionSeen { started: true, limit_reached: true, limit_reset: Some(reset), ..Default::default() };
    e.send(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("limit".into()), folders: vec![], session } });
}

fn pair_of(e: &Engine, key: &str) -> (Cli, Option<String>, String) {
    let c = e.state.agents[key].pending.as_ref().or(e.state.agents[key].choice.as_ref()).unwrap();
    (c.cli, c.account.clone(), c.model.clone())
}

#[test]
fn choice_picks_best_price_adjusted_score_and_skips_closed_pools_and_excluded_models() {
    let rows = standard_rows();
    let (claude_0, _) = catalog_pair(Cli::Claude, 0);
    let (codex_0, _) = catalog_pair(Cli::Codex, 0);

    let mut plain = quota_engine(&rows);
    let c = spawn_r2(&mut plain).unwrap();
    assert_eq!((c.cli, c.account.as_deref(), c.model.as_str()), (Cli::Claude, Some("alpha"), claude_0.as_str()));

    let mut discounted = quota_engine(&rows);
    stance(&mut discounted, "codex", "burn");
    let c = spawn_r2(&mut discounted).unwrap();
    assert_eq!((c.cli, c.account, c.model), (Cli::Codex, None, codex_0.clone()));

    let mut skipped = quota_engine(&rows);
    stance(&mut skipped, "claude alpha", "skip");
    let c = spawn_r2(&mut skipped).unwrap();
    assert_eq!((c.cli, c.account.as_deref()), (Cli::Claude, Some("beta")));

    let mut signed_out = quota_engine(&rows);
    signed_out.accounts.get_mut("alpha").unwrap().auth = ClaudeAuth::Missing;
    let c = spawn_r2(&mut signed_out).unwrap();
    assert_eq!((c.cli, c.account.as_deref()), (Cli::Claude, Some("beta")));

    let mut limited = quota_engine(&rows);
    stance(&mut limited, "codex", "burn");
    reach(&mut limited, None, 300_000);
    let c = spawn_r2(&mut limited).unwrap();
    assert_eq!((c.cli, c.account.as_deref()), (Cli::Claude, Some("alpha")));

    let mut excluded = quota_engine(&rows);
    for name in ["alpha", "beta"] {
        excluded.config.pools.get_mut(name).unwrap().exclude_models = Some(vec![claude_0.clone()]);
    }
    let c = spawn_r2(&mut excluded).unwrap();
    assert_eq!((c.cli, c.model), (Cli::Codex, codex_0));

    let mut none_open = quota_engine(&rows);
    for pool in ["claude alpha", "claude beta", "codex"] {
        stance(&mut none_open, pool, "skip");
    }
    assert!(spawn_r2(&mut none_open).is_err());
}

#[test]
fn engine_choice_moves_across_open_pools_on_limit_and_waits_when_none_is_open() {
    let mut e = quota_engine(&standard_rows());
    let (codex_0, _) = catalog_pair(Cli::Codex, 0);
    spawn_r2(&mut e).unwrap();
    let id = e.start_turn(R2);
    reach(&mut e, Some("alpha"), 300_000);
    end_limit(&mut e, id, 300_000);
    let choices: Vec<_> = e.records("seat.choice").collect();
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[1]["ratings"], "code=2.0");
    assert_eq!(choices[1]["chosen"]["account"], "beta");
    assert_eq!(pair_of(&e, R2).1.as_deref(), Some("beta"));
    assert_eq!(e.due(), vec![R2]);
    assert!(!e.state.asks.values().any(|a| a.open));

    let id = e.start_turn(R2);
    reach(&mut e, Some("beta"), 300_000);
    reach(&mut e, None, 300_000);
    end_limit(&mut e, id, 300_000);
    assert!(matches!(e.state.agents[R2].status, AgentStatus::Waiting { .. }));
    assert!(!e.state.asks.values().any(|a| a.open));
    assert!(e.due().is_empty());
    e.send(Event::Tick);
    assert!(e.due().is_empty());

    e.send(Event::LimitsSeen { limits: vec![week_limit(1, false, e.now)], at: None, whole: None });
    e.send(Event::Tick);
    let choices: Vec<_> = e.records("seat.choice").collect();
    assert_eq!(choices.len(), 3);
    assert_eq!(choices[2]["ratings"], "code=2.0");
    assert_eq!(choices[2]["chosen"]["cli"], "codex");
    assert_eq!((pair_of(&e, R2).0, pair_of(&e, R2).2), (Cli::Codex, codex_0));
    assert_eq!(e.due(), vec![R2]);
    assert_eq!(e.token_count(R2, "TASK-Q"), 1);
    let id = e.start_turn(R2);
    e.send(Event::Tick);
    assert!(e.due().is_empty());
    e.end_reply(id, "reported", false, vec![]);
    assert!(e.state.agents[R2].owed.is_none() && !e.due().contains(&R2.to_owned()));
}

#[test]
fn hand_picked_pair_never_moves_on_limit_and_waits_for_its_own_pool() {
    let mut e = quota_engine(&standard_rows());
    let (claude_1, claude_1_effort) = catalog_pair(Cli::Claude, 1);
    spawn_r2(&mut e).unwrap();
    e.operator(Command::Pick {
        agent: R2.into(),
        model: Some(claude_1.clone()),
        effort: Some(claude_1_effort.as_str().into()),
        cli: None,
        account: Some("alpha".into()),
    });
    let id = e.start_turn(R2);
    reach(&mut e, Some("alpha"), 300_000);
    end_limit(&mut e, id, 300_000);
    assert_eq!(pair_of(&e, R2), (Cli::Claude, Some("alpha".into()), claude_1));
    assert!(matches!(e.state.agents[R2].status, AgentStatus::Waiting { .. }));
    assert_eq!(e.state.agents[R2].not_before, Some(300_000_000));
    assert!(e.due().is_empty());

    e.now = 300_000_001;
    e.send(Event::Tick);
    assert_eq!(e.due(), vec![R2]);
    assert_eq!(pair_of(&e, R2).1.as_deref(), Some("alpha"));
}

#[test]
fn expired_or_unrelated_limit_does_not_hide_a_codex_failure() {
    let (other_codex, _) = catalog_pair(Cli::Codex, 1);
    let mk = |cli, bucket: &str, reset, seen_ms| Limit {
        cli,
        account: None,
        bucket: bucket.into(),
        window: "5h".into(),
        percent: Some(100),
        resets_at: Some(reset),
        reached: true,
        seen_ms,
    };
    for case in 0..5 {
        let mut e = quota_engine(&[(Cli::Codex, 0, 1000.0, 1.0)]);
        spawn_r2(&mut e).unwrap();
        let id = e.start_turn(R2);
        let limit = match case {
            0 => None,
            1 => Some(mk(Cli::Codex, "account", 1, e.now)),
            2 => Some(mk(Cli::Codex, &other_codex, 300_000, e.now)),
            3 => Some(mk(Cli::Agy, "account", 300_000, e.now)),
            _ => Some(mk(Cli::Codex, "account", 300_000, e.now)),
        };
        if let Some(l) = limit {
            e.send(Event::LimitsSeen { limits: vec![l], at: None, whole: None });
        }
        e.send(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
        if case < 4 {
            assert!(matches!(e.state.agents[R2].status, AgentStatus::Error { .. }), "case={case}");
            assert_eq!(e.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).count(), 1, "case={case}");
        } else {
            assert!(matches!(e.state.agents[R2].status, AgentStatus::Waiting { .. }));
            assert!(!e.state.asks.values().any(|a| a.open));
        }
    }
}

#[test]
fn card_resume_keeps_expiry_account_check_and_agent_resume_clears_it() {
    for by_agent in [false, true] {
        let mut e = Engine::seat_engine();
        let (model, effort) = catalog_pair(Cli::Agy, 0);
        let mut r1 = e.state.agents[R1].clone();
        r1.choice = Some(Choice { cli: Cli::Agy, account: None, model, effort, by: "operator".into() });
        e.state.commit(&[Change::PutAgent(r1)]);
        assert_eq!(e.state.agents[R1].choice.as_ref().unwrap().cli, Cli::Agy);
        let account = LoginAccount { line: "line-1".into(), email: Some("u@example.invalid".into()) };
        e.say("researcher-1", "TASK-ONE");
        for progressed in [true, false] {
            let id = e.start_turn(R1);
            let expired = Some(crate::agents::expiry::Expired { account: account.clone(), progressed });
            let session = SessionSeen { started: true, expired, ..Default::default() };
            e.send(Event::JobEnded {
                id,
                end: JobEnd::Finished { reply: Err("expired".into()), folders: vec![], session },
            });
        }
        assert!(matches!(e.state.agents[R1].status, AgentStatus::Error { .. }));
        assert!(crate::agents::expiry::goes_on(&e.state.agents[R1]).is_some_and(|(_, acc)| acc.is_some()));

        if by_agent {
            e.operator(Command::Resume { card: None, agent: Some(R1.into()) });
        } else {
            e.resume(CARD);
        }
        assert_eq!(crate::agents::expiry::goes_on(&e.state.agents[R1]).and_then(|(_, acc)| acc).is_none(), by_agent);
        assert_eq!(e.due(), vec![R1]);
        let next = e.start_turn(R1);
        assert!(e.state.jobs[&next].after_expiry);
    }
}
