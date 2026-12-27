//! A model pick keeps its seat's wall, tools, credentials and authority.

use super::pools::{self, walls_kept};
use mork_types::card::{Card, Mode};
use mork_types::config::{Cli, Config, Effort, MODEL_CATALOG, ReviewKind, Seat, cli_of_model};
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Choice, Fresh, MessageKind, Sender};
use mork_types::view::{AccountChoice, ModelChoice, Setting};
use mork_types::{AgentKey, Command};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::{self, MAIN};
use crate::post::Poster;
use crate::state::State;

fn choices() -> impl Iterator<Item = ModelChoice> {
    MODEL_CATALOG.iter().map(|&(cli, model, label)| ModelChoice { cli, model: model.into(), label: label.into() })
}

/// What a seat's card says of the CLIs its place can keep: nothing for a seat without a card.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Standing {
    pub(crate) outside: bool,
    pub(crate) contained: bool,
}

pub(crate) fn standing(state: &State, a: &Agent) -> Standing {
    standing_on(state, places::card_of(state, &a.place).and_then(|c| state.cards.get(&c)))
}

pub(crate) fn standing_on(state: &State, card: Option<&Card>) -> Standing {
    card.map_or_else(Standing::default, |card| Standing {
        outside: card.mode == Mode::Review && crate::reviews::gate::kind(state, card) == ReviewKind::Outside,
        contained: card.contained,
    })
}

/// The catalog models that a pick for this seat accepts.
pub fn choices_for(state: &State, config: &Config, a: &Agent) -> Vec<ModelChoice> {
    let mut models = offers(config, a, standing(state, a));
    models.retain(|m| place_refuses(state, a, m.cli).is_none());
    models
}

fn container_refuses(key: &AgentKey) -> String {
    format!("{key} works in a container, where only Claude and Codex run: pick a model of theirs")
}

// Why the seat's sandbox or container can't run the CLI.
fn place_refuses(state: &State, a: &Agent, cli: Cli) -> Option<String> {
    let key = &a.key;
    if cli != Cli::Claude && crate::sandbox::of_seat(state, a).is_some() {
        return Some(format!("{key} works in a Docker Sandbox, which runs only Claude: pick a Claude model"));
    }
    (!crate::container::runs(cli) && crate::container::holds(state, a)).then(|| container_refuses(key))
}

fn offers(config: &Config, a: &Agent, at: Standing) -> Vec<ModelChoice> {
    let wall = config.seat_wall(&a.seat);
    choices().filter(|m| walls_kept(wall, &a.seat, at, m.cli)).collect()
}

pub(crate) fn offered(config: &Config, a: &Agent, at: Standing, c: &Choice) -> bool {
    let account_ok = c.cli != Cli::Claude || c.account.as_deref().is_some_and(|acc| config.claude_pool(acc).is_some());
    c.cli.takes(&c.model, c.effort) && walls_kept(config.seat_wall(&a.seat), &a.seat, at, c.cli) && account_ok
}

// The session view and closing turn still use the pair the session launched with.
fn with(config: &Config, a: &Agent, c: Option<&Choice>) -> Option<Seat> {
    let c = c?;
    let label = choices().find(|m| m.cli == c.cli && m.model == c.model);
    let label = label.map_or_else(|| c.model.clone(), |m| m.label);
    let mut seat = config.seat(&a.seat, c.cli, c.model.clone(), label, c.effort);
    seat.account.clone_from(&c.account);
    Some(seat)
}

/// The session's seat with its launched selection, including one the configuration has since dropped.
pub fn seat(config: &Config, a: &Agent) -> Option<Seat> {
    with(config, a, a.choice.as_ref())
}

// A launched pair may still identify its session after a change in review standing disqualifies it.
pub(crate) fn next<'a>(config: &Config, a: &'a Agent, at: Standing) -> Option<&'a Choice> {
    a.pending.iter().chain(&a.choice).find(|c| offered(config, a, at, c))
}

// Its next turn runs on another pool than `pool`, whose own login, reset or choice holds it.
pub(super) fn turn_elsewhere(state: &State, a: &Agent, ctx: Ctx<'_>, pool: &str) -> bool {
    turn_pair(state, a, ctx).is_some_and(|c| pools::pool(c.cli, &c.model, c.account.as_deref()) != pool)
}

// The pair the seat's next turn runs on: a closing turn keeps the one its session launched with.
pub(crate) fn turn_pair_on<'a>(
    state: &State,
    config: &Config,
    a: &'a Agent,
    card: Option<&Card>,
) -> Option<&'a Choice> {
    if super::closing::ending_turn(a) { a.choice.as_ref() } else { next(config, a, standing_on(state, card)) }
}

// The pair the seat's next turn runs on: a closing turn keeps the one its session launched with.
pub(super) fn turn_pair<'a>(state: &State, a: &'a Agent, ctx: Ctx<'_>) -> Option<&'a Choice> {
    let card = places::card_of(state, &a.place).and_then(|c| state.cards.get(&c));
    turn_pair_on(state, ctx.config, a, card)
}

// Model availability applies to every launch, including a closing turn that keeps its session's pair.
pub(super) fn waiting_on_pool(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    let closing = super::closing::ending_turn(a);
    turn_pair(state, a, ctx).is_some_and(|c| {
        let retry = super::resets::retry(state, a, ctx, c.cli, c.account.as_deref(), &c.model);
        let inspect = if closing { retry.is_some() } else { c.by != super::choice::ENGINE };
        let q = pools::quote(state, ctx, c.account.as_deref(), c.cli, &c.model, &Default::default(), retry);
        q.pair_blocked || signs_in(state, ctx, c) || (c.cli == Cli::Vibe && q.auth_blocked) || inspect && q.reached
    })
}

// The pair waits for its Claude pool's login.
fn signs_in(state: &State, ctx: Ctx<'_>, c: &Choice) -> bool {
    pools::sign_in_blocked(state, ctx, c.cli, c.account.as_deref())
}

/// The next turn's seat on the chosen pair.
pub fn launching(state: &State, config: &Config, a: &Agent) -> Option<Seat> {
    let at = standing(state, a);
    with(config, a, next(config, a, at))
}

fn account_of(config: &Config, name: &str) -> AccountChoice {
    let exclude_models = config.claude_pool(name).and_then(|p| p.exclude_models.clone()).unwrap_or_default();
    AccountChoice { name: name.to_owned(), label: config.pool_label(name), exclude_models }
}

fn setting_of(config: &Config, s: Seat) -> Setting {
    let account = s.account.as_deref().filter(|_| s.cli == Cli::Claude).map(|name| account_of(config, name));
    Setting { model: ModelChoice { cli: s.cli, model: s.model, label: s.label }, effort: s.effort, account }
}

/// Its session's model and effort, as the view shows them.
pub fn setting(config: &Config, a: &Agent) -> Option<Setting> {
    with(config, a, a.choice.as_ref()).map(|s| setting_of(config, s))
}

/// A queued pair for the next turn, including the first pick of an unstarted seat.
pub fn pending(state: &State, config: &Config, a: &Agent) -> Option<Setting> {
    let at = standing(state, a);
    with(config, a, a.pending.as_ref().filter(|c| offered(config, a, at, c))).map(|s| setting_of(config, s))
}

/// The configured Claude pools a session may pick, in `mork.toml` order, when any of its choices runs Claude.
pub fn accounts_for(config: &Config, choices: &[ModelChoice]) -> Vec<AccountChoice> {
    if !choices.iter().any(|c| c.cli == Cli::Claude) {
        return Vec::new();
    }
    config.claude_pools().map(|(name, _)| account_of(config, name)).collect()
}

// Changing CLI, Claude account, or Vibe model/effort starts a fresh session; other same-account changes resume.
fn switches(a: &Agent, cli: Cli, account: Option<&str>, model: &str, effort: Effort) -> bool {
    a.choice.as_ref().is_some_and(|c| {
        c.cli != cli
            || (cli == Cli::Claude && c.account.as_deref() != account)
            || (cli == Cli::Vibe && (c.model != model || c.effort != effort))
    })
}

/// A switch at launch that gives the room one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Switch {
    pub from: Seat,
    pub to: Seat,
    pub by: String,
}

/// Records the next turn's selection, retained across config changes. A CLI or Claude account change starts fresh.
pub(super) fn launch(state: &State, config: &Config, a: &mut Agent, now: i64) -> Option<Switch> {
    let at = standing(state, a);
    let to = launching(state, config, a)?;
    let from = switches(a, to.cli, to.account.as_deref(), &to.model, to.effort).then(|| seat(config, a)).flatten();
    let by = next(config, a, at)?.by.clone();
    a.pending = None;
    a.choice = Some(Choice {
        cli: to.cli,
        account: to.account.clone(),
        model: to.model.clone(),
        effort: to.effort,
        by: by.clone(),
    });
    // A full card's builder keeps every maker it ran on, across rollovers and pool switches, for its reviewers' choice.
    if a.role == Role::Builder && !a.key.as_str().ends_with("/dm") {
        a.makers.extend(super::choice::maker(&to.model).map(str::to_owned));
    }
    let from = from?;
    if a.session.is_some() || a.session_started {
        let replaces = a.session.clone().or_else(|| a.fresh.as_ref().and_then(|f| f.replaces.clone()));
        super::fresh::replace(
            state,
            a,
            Fresh { replaces, by: by.clone(), at: now, pending: false, vendor: Some(to.cli) },
        );
    }
    Some(Switch { from, to, by })
}

// The room's line for a switch, in its card's room or its own place: the conversation before it stays where it is.
fn switched(config: &Config, key: &AgentKey, s: &Switch, card: bool) -> String {
    let side = |x: &Seat| match (x.cli, x.account.as_deref()) {
        (Cli::Claude, Some(acc)) => format!("Claude ({}, {}, {})", config.pool_label(acc), x.label, x.effort.as_str()),
        _ => format!("{} ({}, {})", cli_name(x.cli), x.label, x.effort.as_str()),
    };
    let reads = if card { ", which reads the card first" } else { "" };
    format!(
        "`{key}` switched from {} to {}: this turn starts a fresh session{reads}. The conversation before it stays.",
        side(&s.from),
        side(&s.to)
    )
}

/// A switch's line, as `switched` words it, posted when its turn is recorded.
pub(super) fn switch_line(p: &mut Poster<'_>, a: &Agent, s: &Switch) {
    let key = &a.key;
    let card = places::card_of(p.state, &a.place);
    let place = card.as_ref().map_or_else(|| a.place.to_string(), |c| c.as_str().to_owned());
    let text = switched(p.ctx.config, key, s, card.is_some());
    p.post(&place, Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
    let mut data = json!({"agent": key.as_str(), "to": s.to.cli.as_str(), "by": s.by});
    if let Some(acc) = &s.to.account {
        data["account"] = json!(acc);
    }
    p.journal("pick.switch", card.as_ref().map(|c| c.as_str()), data);
}

/// The line that asks the operator to sign a Claude pool in again.
pub fn needs_sign_in(config: &Config, account: &str) -> String {
    let label = config.pool_label(account);
    format!(
        "Claude pool `{label}` (`{account}`) needs re-authentication: run `mork login claude {account}`. The pool stays closed until its credentials refresh. Engine-chosen seats wait if they have no eligible pair."
    )
}

/// A CLI's name in prose.
pub(super) fn cli_name(cli: Cli) -> &'static str {
    match cli {
        Cli::Claude => "Claude",
        Cli::Codex => "Codex",
        Cli::Agy => "agy",
        Cli::Vibe => "Vibe",
    }
}

// The model named, on the CLI named if any: exactly one, else why not.
fn model_of(config: &Config, a: &Agent, at: Standing, want: &str, cli: Option<&str>) -> Result<ModelChoice, String> {
    let cli = match cli.map(str::trim) {
        None => None,
        Some(w) => Some(Cli::parse(w).ok_or_else(|| format!("`{w}` isn't a CLI: claude, codex, agy or vibe"))?),
    };
    let models = offers(config, a, at);
    let on_cli = |m: &&ModelChoice| cli.is_none_or(|c| m.cli == c);
    let mut found: Vec<&ModelChoice> = models.iter().filter(|m| m.model == want).filter(on_cli).collect();
    // The docs say "Sonnet" and "Opus": a label's first word picks its model when no id is named (fac-255).
    let alias = found.is_empty().then(|| {
        let word = |m: &&ModelChoice| m.label.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(want));
        models.iter().filter(word).filter(on_cli).collect::<Vec<_>>()
    });
    if let Some(alias) = alias.filter(|a| !a.is_empty()) {
        if alias.iter().any(|m| m.model != alias[0].model) {
            let mut ids: Vec<&str> = Vec::new();
            for m in &alias {
                if !ids.contains(&m.model.as_str()) {
                    ids.push(m.model.as_str());
                }
            }
            return Err(format!("`{want}` names several models: name one by its id, {}", ids.join(" or ")));
        }
        found = alias;
    }
    if found.is_empty()
        && let Some(e) = withheld(a, at, want, cli)
    {
        return Err(e);
    }
    let list: Vec<&str> = models.iter().map(|m| m.model.as_str()).collect();
    match found.as_slice() {
        [m] => Ok((*m).clone()),
        [] => {
            let on = cli.map(|c| format!(" on {}", cli_name(c))).unwrap_or_default();
            Err(format!("no seat runs `{want}`{on}: the models are {};", list.join(", ")))
        }
        many => many.iter().find(|m| Some(m.cli) == cli_of_model(&m.model)).map(|m| (*m).clone()).ok_or_else(|| {
            format!("seats run `{want}` on more than one CLI: name its CLI, `--cli claude`, `codex`, `agy` or `vibe`")
        }),
    }
}

// A known model missing from the offers is barred either by its container or by its host wall.
fn withheld(a: &Agent, at: Standing, want: &str, cli: Option<Cli>) -> Option<String> {
    let word = |m: &ModelChoice| m.label.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(want));
    choices().any(|m| cli.is_none_or(|c| m.cli == c) && (m.model == want || word(&m))).then(|| {
        if at.contained {
            container_refuses(&a.key)
        } else {
            format!("`{}` runs unwalled, its deny list Claude Code's alone: choose a Claude model", a.key)
        }
    })
}

const OPERATOR_EFFORTS: &str = "low, medium, high, xhigh or max";

fn account_choice_hint(operator: bool, eligible: &[&str]) -> String {
    let list = eligible.join(", ");
    if operator {
        format!("pass `--account <name>` ({list})")
    } else {
        format!("the operator must choose an account ({list})")
    }
}

fn resolve_pick_account(
    config: &Config,
    model: &ModelChoice,
    current: Option<&Choice>,
    account: Option<&str>,
    operator: bool,
) -> Result<Option<String>, String> {
    if model.cli != Cli::Claude {
        if account.is_some() {
            return Err("`--account` applies only to Claude models".into());
        }
        return Ok(None);
    }
    if config.claude_pools().next().is_none() {
        return Err("no Claude pools are configured under `[pools]`".into());
    }
    let eligible: Vec<&str> =
        config.claude_pools().filter(|(_, p)| p.allows_model(&model.model)).map(|(name, _)| name).collect();
    if let Some(raw) = account.map(str::trim) {
        let name = config.resolve_claude_account(raw).ok_or_else(|| {
            let configured: Vec<_> = config.claude_pools().map(|(name, _)| name).collect();
            format!("no Claude pool `{raw}`: configured Claude pools are {}", configured.join(", "))
        })?;
        if !eligible.contains(&name) {
            return Err(format!("Claude pool `{name}` excludes `{}`", model.model));
        }
        return Ok(Some(name.to_owned()));
    }
    if eligible.is_empty() {
        return Err(format!("every configured Claude pool excludes `{}`", model.model));
    }
    if let Some(acc) = current
        .filter(|c| c.cli == Cli::Claude)
        .and_then(|c| c.account.as_deref())
        .filter(|acc| config.claude_pool(acc).is_some())
    {
        return if eligible.contains(&acc) {
            Ok(Some(acc.to_owned()))
        } else {
            Err(format!("Claude pool `{acc}` excludes `{}`: {}", model.model, account_choice_hint(operator, &eligible)))
        };
    }
    match eligible.as_slice() {
        [only] => Ok(Some((*only).to_owned())),
        many => Err(format!("more than one Claude pool allows this model: {}", account_choice_hint(operator, many))),
    }
}

struct PickRequest<'a> {
    model: Option<&'a str>,
    effort: Option<&'a str>,
    cli: Option<&'a str>,
    account: Option<&'a str>,
}

fn selection(
    config: &Config,
    a: &Agent,
    at: Standing,
    req: PickRequest<'_>,
    operator: bool,
) -> Result<(Setting, Option<String>), String> {
    let PickRequest { model, effort, cli, account } = req;
    // An account alone may move a Claude pair off a pool that has left the configuration.
    let unoffered = || a.pending.as_ref().or(a.choice.as_ref()).filter(|c| c.cli == Cli::Claude && account.is_some());
    let now = next(config, a, at).or_else(unoffered);
    let m = match model.map(str::trim) {
        None if cli.is_some() => return Err("`cli` names a model's CLI: name the model too".into()),
        None => {
            let now = now.ok_or("name both a model and an effort")?;
            model_of(config, a, at, &now.model, Some(now.cli.as_str()))?
        }
        Some(want) => model_of(config, a, at, want, cli)?,
    };
    let effort = match effort.map(str::trim) {
        None => now.ok_or("name both a model and an effort")?.effort,
        Some(word) => Effort::parse(word).ok_or_else(|| format!("`{word}` isn't an effort: {OPERATOR_EFFORTS}"))?,
    };
    if !m.cli.takes(&m.model, effort) {
        let list: Vec<&str> = m.cli.efforts(&m.model).iter().map(|e| e.as_str()).collect();
        let valid = match list.as_slice() {
            [] => String::new(),
            [only] => (*only).to_owned(),
            [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
        };
        return Err(format!("{} takes no `{}`: name an effort, {valid}", m.label, effort.as_str()));
    }
    let account = resolve_pick_account(config, &m, now, account, operator)?;
    Ok((Setting { model: m, effort, account: None }, account))
}

// Moving to another pool drops the old pool's wait; same-pool picks clear only once that pool opens.
fn leave_wait(a: &mut Agent, picked_pool: &str, open: bool) {
    let AgentStatus::Waiting { pool, .. } = &a.status else { return };
    let waiting = pool
        .as_ref()
        .map(|w| w.pool.clone())
        .or_else(|| a.choice.as_ref().map(|c| pools::pool(c.cli, &c.model, c.account.as_deref())));
    if waiting.as_deref().is_none_or(|w| w != picked_pool) {
        a.status = AgentStatus::Idle;
        a.not_before = None;
    } else if open {
        a.not_before = None;
    }
}

pub(crate) fn apply_pick(a: &mut Agent, choice: Choice) {
    let same = a.choice.as_mut().is_some_and(|c| {
        if (c.cli, c.account.as_deref(), &c.model, c.effort)
            != (choice.cli, choice.account.as_deref(), &choice.model, choice.effort)
        {
            return false;
        }
        c.by.clone_from(&choice.by);
        true
    });
    a.pending = (!same).then_some(choice);
}

/// Resolves a `pick` target string to an agent key without checking whether the agent exists.
pub(crate) fn resolve_key(name: &str) -> Option<AgentKey> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    Some(if name.contains('/') { AgentKey::new(name) } else { AgentKey::new(format!("{MAIN}/{name}")) })
}

/// Queues a pick for the agent's next turn. Picking its current selection records who picked it and
/// clears any pending pick.
pub(super) fn pick(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Pick { agent: name, model, effort, cli, account } = cmd else { return Decision::default() };
    let Some(key) = resolve_key(name).filter(|_| model.is_some() || effort.is_some() || account.is_some()) else {
        return Decision::refused(
            "name the agent and a model, an effort or an account: `pick ex-550/builder --effort high`",
        );
    };
    let Some(agent) = state.agents.get(&key) else { return Decision::refused(format!("no agent `{key}`")) };
    let at = standing(state, agent);
    let operator = *from == Sender::Operator;
    let by = from.label();
    let req = PickRequest {
        model: model.as_deref(),
        effort: effort.as_deref(),
        cli: cli.as_deref(),
        account: account.as_deref(),
    };
    let (Setting { model: m, effort, .. }, account) = match selection(ctx.config, agent, at, req, operator) {
        Ok(s) => s,
        Err(e) => return Decision::refused(e),
    };
    if let Some(why) = place_refuses(state, agent, m.cli) {
        return Decision::refused(why);
    }
    let picked_pool = pools::pool(m.cli, &m.model, account.as_deref());
    let open = pools::open(state, ctx, m.cli, account.as_deref(), &m.model);
    let mut a = agent.clone();
    apply_pick(&mut a, Choice { cli: m.cli, account: account.clone(), model: m.model.clone(), effort, by: by.clone() });
    if a.retiring.is_none() {
        leave_wait(&mut a, &picked_pool, open);
    }
    let fresh = a.pending.is_some() && switches(agent, m.cli, account.as_deref(), &m.model, effort);
    let mut body = json!({"agent": key.as_str(), "cli": m.cli.as_str(), "model": m.model, "effort": effort.as_str(),
                          "pending": a.pending.is_some(), "fresh": fresh});
    if let Some(acc) = &account {
        body["account"] = json!(acc);
    }
    let mut row = body.clone();
    row["by"] = json!(by);
    let mut d = Decision::ok(json!({"pick": body}));
    d.journal("pick", places::card_of(state, &a.place).as_ref().map(|c| c.as_str()), row);
    let mut p = Poster::for_ctx(state, ctx);
    super::foremen::put_picked(&mut p, a);
    p.finish(&mut d);
    d
}
