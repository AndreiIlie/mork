mod door;
mod gates;
mod lookbacks;
mod memories;
mod messages;
mod permissions;
mod pull_requests;
mod queue;
mod quota;
mod rooms;
mod stops;
mod verification;

use std::cell::Cell;
use std::collections::BTreeMap;

use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::ask::{AskKind, Color};
use mork_types::card::{Approval, ApprovedVia, Card, Mode, Stage};
use mork_types::choice::Scores;
use mork_types::config::{Cli, Config, Effort, ForgeConfig, MergeMode, PoolConfig};
use mork_types::job::JobKind;
use mork_types::reply::{Finding, Role, SCHEMA_VERSION};
use mork_types::state::{Choice, Job, MessageKind, Owed, Place as RoomPlace, Sender};
use mork_types::usage::{ClaudeAccountStatus, ClaudeAuth};
use mork_types::work::Purpose;
use mork_types::{ActionId, AgentKey, Command, JobId};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision, Event, JobEnd, Journal, SessionSeen, decide};
use crate::messages::places::Who;
use crate::reviews::registry::{Folder, Found, Place};
use crate::state::{Change, State};

const CARD: &str = "app-1";
const BASE: &str = "base";
const HEAD: &str = "first";
const IMAGE: &str = "image-a";
const ISSUE: &str = "empty cache loses the first item";
const FAILURE: &str = "failed_case_42";
const PR: &str = "pr-app-7";
const BUILDER: &str = "app-1/builder";
const R1: &str = "app-1/researcher-1";
const R2: &str = "app-1/researcher-2";

struct Engine {
    state: State,
    config: Config,
    scores: Scores,
    now: i64,
    journal: Vec<Journal>,
    accounts: BTreeMap<String, ClaudeAccountStatus>,
    next_job: Cell<u64>,
}

fn clone_engine(e: &Engine) -> Engine {
    Engine {
        state: e.state.clone(),
        config: e.config.clone(),
        scores: e.scores.clone(),
        now: e.now,
        journal: e.journal.clone(),
        accounts: e.accounts.clone(),
        next_job: Cell::new(e.next_job.get()),
    }
}

fn put_place(e: &mut Engine, place: &str) {
    e.state.commit(&[Change::PutPlace(RoomPlace { id: place.into(), next_number: 1 })]);
}

fn put_agent(e: &mut Engine, key: &str, role: Role, place: &str, parent: Option<&str>) {
    let seat = if role == Role::Foreman && e.state.cards.get(place).is_some_and(|c| c.mode == Mode::Review) {
        mork_types::config::foreman_seat(true)
    } else {
        role.as_str()
    };
    let who = Who { key: AgentKey::new(key), seat: seat.into(), role, place: place.into() };
    let mut a = crate::post::new_agent(&who);
    a.parent = parent.map(AgentKey::new);
    e.state.commit(&[Change::PutAgent(a)]);
}

fn put_card(e: &mut Engine, card: &str, project: &str, mode: Mode, stage: Stage) -> Card {
    put_place(e, card);
    let mut c = Card::new(card.into(), project, "Title", mode, 1, e.now);
    c.stage = stage;
    e.state.commit(&[Change::PutCard(Box::new(c.clone()))]);
    c
}

fn catalog_pair(cli: Cli, pos: usize) -> (String, Effort) {
    let m = crate::agents::models::choices().filter(|m| m.cli == cli).nth(pos).unwrap();
    let efforts = m.cli.efforts(&m.model);
    let effort = efforts.iter().copied().find(|e| *e == Effort::High).unwrap_or(efforts[0]);
    (m.model, effort)
}

#[track_caller]
fn only<T: std::fmt::Debug>(items: impl Iterator<Item = T>) -> T {
    let mut items: Vec<_> = items.collect();
    assert_eq!(items.len(), 1, "{items:?}");
    items.pop().unwrap()
}

fn checks(head: &str, image: &str, exit: i32) -> Value {
    json!({"head":head, "exit":exit, "located":[], "folder_commit":format!("{image} check"),
           "by":{"command":"check", "plain":true, "image":image}})
}

fn run(commit: &str, tree: &str, image: &str, exit: i32, checking: bool) -> Value {
    let clean = json!({"head":commit, "tree":tree, "clean":true, "tracked_clean":true});
    json!({"head":commit, "before":clean, "after":clean, "image":image,
           "checks":checking.then(|| checks(commit, image, exit)), "ran":!checking,
           "exit":(!checking).then_some(exit), "output":if exit == 0 { "" } else { FAILURE }})
}

impl Engine {
    fn local() -> Self {
        let config = serde_json::from_value(json!({
            "mork":{}, "git":{"author":"Test <test@example.invalid>"},
            "projects":{"app":{"repo":"/app", "base":"main", "checks":"check",
                "board":{"kind":"markdown","path":"/board"}, "container":{"image":"app"}}}
        }))
        .unwrap();
        Self {
            state: State::default(),
            config,
            scores: Scores::default(),
            now: 1000,
            journal: vec![],
            accounts: BTreeMap::new(),
            next_job: Cell::new(0),
        }
    }

    fn hosted(merge: MergeMode) -> Self {
        let mut e = Self::local();
        e.config.projects.get_mut("app").unwrap().forge =
            ForgeConfig::Bitbucket { workspace: "team".into(), slug: "app".into(), merge, review_tag: None };
        e
    }

    fn with_suite(mut self) -> Self {
        self.config.projects.get_mut("app").unwrap().test = "suite".into();
        self
    }

    fn with_ctx<T>(&self, read: impl FnOnce(Ctx<'_>) -> T) -> T {
        read(Ctx {
            now: self.now,
            config: &self.config,
            scores: &self.scores,
            checkout_refused: None,
            unavailable_ports: &Default::default(),
            claude_accounts: &self.accounts,
            vibe_status: &Default::default(),
            reservation_costs: None,
        })
    }

    fn send(&mut self, event: Event) -> Decision {
        self.now += 1;
        let d = self.with_ctx(|ctx| decide(&self.state, &event, ctx));
        self.state.commit(&d.changes);
        self.journal.extend(d.journal.iter().cloned());
        d
    }

    fn operator(&mut self, cmd: Command) -> Value {
        self.send(Event::Command { from: Sender::Operator, cmd }).answer.unwrap().unwrap()
    }

    fn resume(&mut self, card: &str) {
        self.operator(Command::Resume { card: Some(card.into()), agent: None });
    }

    fn cut(&mut self, card: &str) {
        let id = self.start_job(card);
        self.send(Event::JobEnded { id, end: JobEnd::Cut { session: Default::default(), lost: None } });
    }

    fn held(&mut self, card: &str, kind: AskKind) {
        self.send(Event::Tick);
        let ask = only(self.state.asks.values().filter(|a| a.open && a.place == card));
        assert_eq!((ask.color, ask.kind), (Color::Red, kind));
        assert!(self.landings().is_empty());
        assert!(!self.state.owed_work.values().any(|w| w.card().is_some_and(|id| id == card)));
    }

    fn requests(&self) -> impl Iterator<Item = &str> {
        self.state
            .messages_in(CARD)
            .filter(|m| m.kind == MessageKind::Request && m.to.as_deref() == Some("builder"))
            .map(|m| m.text.as_str())
    }

    fn records(&self, kind: &str) -> impl Iterator<Item = &Value> {
        self.journal.iter().filter(move |j| j.kind == kind).map(|j| &j.data)
    }

    fn room(&self) -> mork_types::view::PlaceView {
        self.with_ctx(|ctx| crate::views::place::place(&self.state, CARD, None, &Default::default(), ctx))
    }

    fn container(&mut self, card: &str, role: &str, at: Option<&str>) {
        let key = format!("{card}/{role}");
        let c = serde_json::from_value(json!({
            "name":key, "agent":key, "card":card, "run":1, "project":"app", "docker":"",
            "image":"app", "image_id":IMAGE, "phase":"live", "up":true, "stands":at, "given":at
        }))
        .unwrap();
        self.state.commit(&[Change::PutContainer(Box::new(c))]);
    }

    fn job(&self, owner: &str, kind: JobKind, purpose: Option<Purpose>) -> Box<Job> {
        let n = self.next_job.get();
        self.next_job.set(n + 1);
        let id = format!("job-{}-{n}", self.now);
        serde_json::from_value(json!({
            "id":id, "kind":kind, "owner":owner, "purpose":purpose, "status":"launching",
            "spec":{"id":id, "kind":kind, "owner":owner, "format":1, "argv":[], "cwd":"",
                    "env":{}, "mork_bin":"", "created_ms":self.now},
            "stdin":"", "io_files":{}, "io_copies":{}, "stop_requested":false, "limits_at":0
        }))
        .unwrap()
    }

    #[track_caller]
    fn work(&self, card: &str) -> &Purpose {
        only(self.state.owed_work.values().filter(|w| w.card().is_some_and(|id| id == card)))
    }

    fn start_job(&mut self, card: &str) -> JobId {
        let work = self.work(card).clone();
        self.record(work)
    }

    fn record(&mut self, work: Purpose) -> JobId {
        let card = work.card().unwrap();
        let kind = if matches!(work, Purpose::TrainRun { .. }) { JobKind::Check } else { JobKind::Bundle };
        let job = self.job(&format!("{card}/work"), kind, Some(work));
        let id = job.id.clone();
        self.send(Event::JobRecorded { job });
        self.send(Event::JobRunning { id: id.clone() });
        id
    }

    fn finish(&mut self, id: JobId, value: Value, folders: Vec<Folder>) {
        let end = JobEnd::Finished { reply: Ok(value), folders, session: Default::default() };
        self.send(Event::JobEnded { id, end });
    }

    fn answer(&mut self, card: &str, value: Value) {
        let id = self.start_job(card);
        self.finish(id, value, vec![]);
    }

    fn turn(&mut self, owner: &str, outcome: &str, folders: Vec<Folder>) {
        let job = self.job(owner, JobKind::Turn, None);
        let id = job.id.clone();
        self.send(Event::TurnPrepared { job, session: None });
        self.send(Event::JobRunning { id: id.clone() });
        let mut reply = json!({
            "schema":SCHEMA_VERSION, "outcome":outcome, "messages":[], "findings":[], "risks":[],
            "hand":{"color":"grey", "headline":outcome, "message":"", "ask":false},
            "review":(outcome == "built").then_some(3.0),
        });
        if !folders.is_empty() {
            reply["accepted"] = json!(["new/issue"]);
            reply["fix_difficulty"] = json!("backend=2.0");
        }
        self.finish(id, reply, folders);
    }

    fn pending(&self) -> impl Iterator<Item = &Action> {
        self.state.actions.values().filter(|a| a.status == ActionStatus::Pending && !a.cancelled)
    }

    fn landings(&self) -> Vec<&ActionWhat> {
        self.pending()
            .map(|a| &a.what)
            .filter(|w| {
                matches!(
                    w,
                    ActionWhat::MoveBase { .. }
                        | ActionWhat::Push { .. }
                        | ActionWhat::OpenPr { .. }
                        | ActionWhat::Merge { .. }
                )
            })
            .collect()
    }

    #[track_caller]
    fn start_action(&mut self, pick: impl Fn(&ActionWhat) -> bool) -> ActionId {
        let id = only(self.pending().filter(|a| pick(&a.what))).id.clone();
        self.start(id.clone());
        id
    }

    fn start(&mut self, id: ActionId) {
        self.send(Event::ActionStarted { id: id.clone(), prepared: None });
        assert_eq!(self.state.actions[&id].status, ActionStatus::Started);
    }

    fn done(&mut self, id: ActionId, value: Value) {
        self.send(Event::ActionReturned { id, result: Ok(value) });
    }

    fn fetch(&mut self, base: &str) {
        self.fetch_tips(json!({"base_tip":base, "tips":{"main":base}}));
    }

    fn fetch_tips(&mut self, tips: Value) {
        // A poll can already be in flight when verification requests its own fetch.
        let fetches = self.pending().filter(|a| matches!(a.what, ActionWhat::Fetch { .. }));
        let id = fetches.max_by_key(|a| a.created_ms).unwrap().id.clone();
        self.start(id.clone());
        self.done(id, tips);
        // A fetch can also owe a ref refresh in a builder's clone, independently of making its candidate.
        let refreshes = self.state.owed_work.values().filter(|w| matches!(w, Purpose::Bundle { refresh: Some(_), .. }));
        for work in refreshes.cloned().collect::<Vec<_>>() {
            let id = self.record(work);
            self.finish(id, json!({}), vec![]);
        }
    }

    fn read_open_pr(&mut self, dest: &str) -> Decision {
        let tagged = self.config.projects["app"].forge.has_review_trigger();
        let pr = serde_json::from_value(json!({
            "pr":7, "head":HEAD, "branch":"topic", "dest":dest, "title":"Review update", "ours":false, "author":"colleague",
            "review_requested":tagged
        })).unwrap();
        self.send(Event::OpenPrsRead { project: "app".into(), prs: vec![pr] })
    }

    fn pr_candidate() -> Self {
        let mut e = Self::hosted(MergeMode::Approval).with_suite();
        e.read_open_pr("main");
        e.fetch(BASE);
        e.candidate(PR, HEAD, BASE, HEAD, HEAD);
        e
    }

    fn candidate_checks(&mut self, card: &str, commit: &str, tree: &str, image: &str, exit: i32) {
        assert!(matches!(self.work(card), Purpose::TrainRun {checks:true, test:None, commit:h, ..} if h == commit));
        self.answer(card, run(commit, tree, image, exit, true));
    }

    fn submit(&mut self, card: &str, head: &str, base: &str) {
        self.submit_file(card, head, base, head);
    }

    fn capture_head(&mut self, card: &str, head: &str, base: &str, file: &str) {
        assert!(matches!(self.work(card), Purpose::Bundle { base_in: None, refresh: None, .. }));
        self.answer(card, json!({"branch":card, "head":head, "clean":true, "dirty":[], "bundle":true}));
        let id = self.start_action(|w| matches!(w, ActionWhat::Take { card:c, head:h, .. } if c == card && h == head));
        self.done(
            id,
            json!({"head":head, "fork":base, "base_tip":base, "changed":["lib.rs"],
                             "lines":1, "rewrites_pushed":false, "contents":{"lib.rs":file}}),
        );
    }

    fn submit_file(&mut self, card: &str, head: &str, base: &str, file: &str) {
        if !self.state.cards.contains_key(card) {
            let mut c = Card::new(card.into(), "app", "Feature", Mode::Full, 1, self.now);
            c.stage = Stage::Build;
            c.branch = Some(card.into());
            c.base_tip = Some(base.into());
            c.approval = Some(Approval { by: Sender::Operator, via: ApprovedVia::Approve, at_ms: self.now });
            let mut a = crate::post::new_agent(&crate::messages::requests::agent_of(&c.id, Role::Builder));
            a.owed = Some(Owed::Wake);
            self.state.commit(&[Change::PutCard(Box::new(c)), Change::PutAgent(a)]);
            self.container(card, "builder", Some(base));
        }
        self.turn(&format!("{card}/builder"), "built", vec![]);
        self.capture_head(card, head, base, file);
    }

    fn import(&mut self, tip: &str) {
        assert!(matches!(self.work(CARD), Purpose::Bundle {base_in:Some(at), pushed:false, ..} if at == tip));
        let head = self.state.cards[CARD].head.clone().unwrap_or_else(|| HEAD.into());
        self.answer(CARD, json!({"branch":CARD, "head":head, "clean":true, "dirty":[], "bundle":true}));
    }

    // The submitted head's candidate on `base`, which is the head itself, and its checks.
    fn checked(&mut self, card: &str, (head, tree): (&str, &str), base: &str, exit: i32) {
        self.fetch(base);
        self.candidate(card, head, base, head, tree);
        self.candidate_checks(card, head, tree, IMAGE, exit);
    }

    fn candidate(&mut self, card: &str, head: &str, base: &str, commit: &str, tree: &str) {
        assert!(matches!(self.work(card), Purpose::Candidate { head:h, on, .. } if h == head && on == base));
        self.answer(
            card,
            json!({"conflicts":[], "commit":commit, "tree":tree, "contents":{"lib.rs":tree}, "image":IMAGE}),
        );
    }

    fn verify(&mut self, card: &str, head: &str, base: &str) {
        self.verify_file(card, head, base, head);
    }

    fn verify_file(&mut self, card: &str, head: &str, base: &str, file: &str) {
        self.submit_file(card, head, base, file);
        self.checked(card, (head, file), base, 0);
    }

    fn suite(&mut self, card: &str, commit: &str, tree: &str, image: &str, exit: i32) {
        assert!(matches!(self.work(card), Purpose::TrainRun { commit:h, test:Some(t), checks:false, .. }
            if h == commit && t == "suite"));
        self.answer(card, run(commit, tree, image, exit, false));
    }

    fn review(&mut self, card: &str, commit: &str, finding: Option<&str>) {
        let subject = &self.state.cards[card];
        let review = if subject.mode == Mode::Review { card.into() } else { crate::reviews::gate::id_of(subject) };
        let owner = format!("{review}/foreman");
        if !self.state.containers.contains_key(&owner) {
            self.container(&review, "foreman", None);
        }
        self.send(Event::Tick);
        let clone = only(self.state.owed_work.values().filter(
            |w| matches!(w, Purpose::SeatClone { agent, at, round:Some(_), .. } if agent == &owner && at == commit),
        ));
        let job = self.record(clone.clone());
        self.finish(job, json!({"at":commit}), vec![]);
        if let Some(summary) = finding {
            let finding =
                Finding { file: "lib.rs".into(), line: 1, summary: summary.into(), proof: "missing value".into() };
            let folder =
                Folder { place: Place::New("issue".into()), found: Found::Kept { hash: "hash".into(), finding } };
            self.turn(&owner, "review-fail", vec![folder]);
        } else {
            self.turn(&owner, "review-pass", vec![]);
        }
    }

    fn expect_move(&self, card: &str, base: &str, head: &str) {
        assert!(matches!(self.landings().as_slice(),
            [ActionWhat::MoveBase {card:c, from, target, ..}] if c == card && from == base && target == head));
    }

    fn with_project(mut self, name: &str) -> Self {
        let project = serde_json::from_value(json!({
            "repo":format!("/{name}"), "base":"main", "checks":"check",
            "board":{"kind":"markdown","path":format!("/board-{name}")}, "container":{"image":name}
        }))
        .unwrap();
        self.config.projects.insert(name.into(), project);
        self
    }

    fn with_scores(mut self) -> Self {
        use mork_types::config::{Cli, PoolConfig};
        use mork_types::usage::{Held, Stance};

        let m = crate::agents::models::choices().find(|m| m.cli == Cli::Codex).unwrap();
        let effort = m.cli.efforts(&m.model)[0];
        let pool = m.cli.as_str().to_owned();
        self.config.pools.insert(pool.clone(), PoolConfig { monthly: Some(1), ..Default::default() });
        self.state.commit(&[Change::PutStance(Held { pool, stance: Stance::Burn, until_ms: None })]);
        let seats =
            ["builder.reasoning", "builder.backend", "review-foreman", "researcher.code", "reviewer.correctness"];
        let rows: Vec<_> = seats
            .into_iter()
            .map(|seat| json!({"seat":seat, "cli":m.cli, "model":m.model, "effort":effort, "elo":1, "price":1}))
            .collect();
        self.scores = Scores::parse(
            &json!({"demand":{"default":[1,1,1,1,1]}, "fixed":{"pulse":1, "deep-sweep":1, "pr-review":1}, "scores":rows})
                .to_string(),
        )
        .unwrap();
        self
    }

    #[track_caller]
    fn assert_ok(&mut self, from: Sender, cmd: Command) -> Value {
        self.send(Event::Command { from, cmd }).answer.unwrap().unwrap()
    }

    #[track_caller]
    fn assert_buzzed(&mut self, from: Sender, cmd: Command) {
        let before = self.state.clone();
        let d = self.send(Event::Command { from, cmd });
        let err = d.answer.unwrap().unwrap_err();
        assert_eq!(err.code, mork_types::protocol::ErrorCode::Buzz, "{err:?}");
        assert!(d.changes.is_empty(), "{:?}", d.changes);
        assert!(d.intents.is_empty(), "{:?}", d.intents);
        assert_eq!(self.state, before);
        assert_eq!(d.journal.len(), 1, "{:?}", d.journal);
        assert_eq!(d.journal[0].kind, "buzz");
    }

    #[track_caller]
    fn assert_refused(&mut self, from: Sender, cmd: Command) {
        let before = self.state.clone();
        let d = self.send(Event::Command { from, cmd });
        let err = d.answer.unwrap().unwrap_err();
        assert_eq!(err.code, mork_types::protocol::ErrorCode::Refused, "{err:?}");
        assert!(d.changes.is_empty(), "{:?}", d.changes);
        assert!(d.intents.is_empty(), "{:?}", d.intents);
        assert_eq!(self.state, before);
        assert!(d.journal.is_empty(), "{:?}", d.journal);
    }

    fn claude_pool(&mut self, name: &str, auth: ClaudeAuth, points_per_dollar: Option<f64>) {
        self.config.pools.insert(
            name.into(),
            PoolConfig { cli: Some(Cli::Claude), monthly: Some(1), points_per_dollar, ..Default::default() },
        );
        self.accounts.insert(name.into(), ClaudeAccountStatus { auth, stamp: Some("s1".into()) });
    }

    fn set_pair(&mut self, key: &str, cli: Cli, account: Option<&str>, pos: usize) {
        let (model, effort) = catalog_pair(cli, pos);
        let mut a = self.state.agents[key].clone();
        a.choice = Some(Choice { cli, account: account.map(str::to_owned), model, effort, by: "operator".into() });
        self.state.commit(&[Change::PutAgent(a)]);
    }

    fn seat_engine() -> Self {
        let mut e = Self::local();
        e.config.pools.insert("codex".into(), PoolConfig { monthly: Some(1), ..Default::default() });
        let mut c = put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
        c.base_tip = Some(BASE.into());
        c.approval = Some(Approval { by: Sender::Operator, via: ApprovedVia::Approve, at_ms: e.now });
        e.state.commit(&[Change::PutCard(Box::new(c))]);
        for (key, role, place, parent) in
            [(BUILDER, Role::Builder, CARD, None), (R1, Role::Researcher, "app-1/researcher-1/dm", Some(BUILDER))]
        {
            put_agent(&mut e, key, role, place, parent);
            e.set_pair(key, Cli::Codex, None, 0);
            e.container(CARD, key.rsplit('/').next().unwrap(), Some(BASE));
        }
        e
    }

    fn say(&mut self, to: &str, text: &str) -> Decision {
        self.send(Event::Command {
            from: Sender::Operator,
            cmd: Command::Say {
                place: CARD.into(),
                to: Some(to.into()),
                text: text.into(),
                images: None,
                kind: None,
                delivery: None,
                ask: None,
                choice: None,
            },
        })
    }

    fn due(&self) -> Vec<String> {
        self.with_ctx(|ctx| crate::agents::turns::due(&self.state, ctx)).into_iter().map(|k| k.to_string()).collect()
    }

    fn plan(&self, key: &str) -> Option<crate::agents::turns::TurnPlan> {
        self.with_ctx(|ctx| crate::agents::turns::plan(&self.state, &AgentKey::new(key), ctx))
    }

    fn token_count(&self, key: &str, word: &str) -> usize {
        self.plan(key).map_or(0, |p| p.prompt.matches(word).count())
    }

    fn start_turn(&mut self, key: &str) -> JobId {
        let p = self.plan(key).unwrap();
        self.now += 1;
        let mut job = self.job(key, JobKind::Turn, None);
        job.stdin = p.prompt;
        job.specification_bytes = p.specification_bytes;
        let id = job.id.clone();
        self.send(Event::TurnPrepared { job, session: Some("s".into()) });
        self.send(Event::JobRunning { id: id.clone() });
        id
    }

    fn end_reply(&mut self, id: JobId, outcome: &str, ask: bool, taken: Vec<u64>) {
        let reply = json!({
            "schema": SCHEMA_VERSION, "outcome": outcome, "messages": [], "findings": [], "risks": [],
            "hand": {"color": "grey", "headline": outcome, "message": if ask { "need answer" } else { "" }, "ask": ask},
            "review": (outcome == "built").then_some(3.0),
        });
        let session = SessionSeen { started: true, answered: true, taken, ..Default::default() };
        self.send(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), folders: vec![], session } });
    }
}
