//! A model pick keeps its seat's wall, tools, credentials and authority.

use super::pools::{self, walls_kept};
use mork_types::card::{Card, Mode};
use mork_types::config::{Cli, Config, Effort, MODEL_CATALOG, ReviewKind, Seat, cli_of_model};
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Choice, Fresh, MessageKind, Sender};
use mork_types::view::{ModelChoice, Setting};
use mork_types::{AgentKey, Command};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::{self, MAIN};
use crate::post::Poster;
use crate::state::State;

/// The catalog's models, as every picker offers them.
pub(crate) fn choices() -> impl Iterator<Item = ModelChoice> {
    MODEL_CATALOG.iter().map(|&(cli, model, label)| ModelChoice { cli, model: model.into(), label: label.into() })
}

/// The review kind that governs the seat's wall.
pub fn standing(state: &State, a: &Agent) -> Option<ReviewKind> {
    let card = places::card_of(state, &a.place).and_then(|c| state.cards.get(&c))?;
    standing_on(state, card)
}

pub(crate) fn standing_on(state: &State, card: &Card) -> Option<ReviewKind> {
    (card.mode == Mode::Review).then(|| crate::reviews::gate::kind(state, card))
}

/// The catalog pairs the operator can select for this seat's wall.
pub fn choices_for(state: &State, config: &Config, a: &Agent) -> Vec<ModelChoice> {
    offers(config, a, standing(state, a))
}

// An Arena seat is always walled, whatever its seat's settings say (fac-836).
fn wall_of(config: &Config, a: &Agent) -> mork_types::config::Wall {
    if a.role.arena() { mork_types::config::Wall::Full } else { config.seat_wall(&a.seat) }
}

fn offers(config: &Config, a: &Agent, at: Option<ReviewKind>) -> Vec<ModelChoice> {
    let wall = wall_of(config, a);
    choices().filter(|m| walls_kept(wall, &a.seat, at, m.cli)).collect()
}

pub(crate) fn offered(config: &Config, a: &Agent, at: Option<ReviewKind>, c: &Choice) -> bool {
    c.cli.takes(&c.model, c.effort) && walls_kept(wall_of(config, a), &a.seat, at, c.cli)
}

// The session view and closing turn still use the pair the session launched with.
fn with(config: &Config, a: &Agent, c: Option<&Choice>) -> Option<Seat> {
    let c = c?;
    let label = choices().find(|m| m.cli == c.cli && m.model == c.model);
    let label = label.map_or_else(|| c.model.clone(), |m| m.label);
    // The advisor is Claude Code's alone (fac-5).
    let mut seat = config.seat(&a.seat, c.cli, c.model.clone(), label, c.effort);
    seat.wall = wall_of(config, a);
    Some(seat)
}

/// The session's seat with its launched selection, including one the configuration has since dropped.
pub fn seat(config: &Config, a: &Agent) -> Option<Seat> {
    with(config, a, a.choice.as_ref())
}

// A launched pair may still identify its session after a change in review standing disqualifies it.
pub(crate) fn next<'a>(config: &Config, a: &'a Agent, at: Option<ReviewKind>) -> Option<&'a Choice> {
    a.pending.iter().chain(&a.choice).find(|c| offered(config, a, at, c))
}

pub(super) fn pending_on_open_pool(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    a.pending
        .as_ref()
        .is_some_and(|c| offered(ctx.config, a, standing(state, a), c) && pools::open(state, ctx, c.cli, &c.model))
}

// The pair the seat's next turn runs on: a closing turn keeps the one its session launched with.
pub(super) fn turn_pair<'a>(state: &State, a: &'a Agent, ctx: Ctx<'_>) -> Option<&'a Choice> {
    if super::closing::ending_turn(a) { a.choice.as_ref() } else { next(ctx.config, a, standing(state, a)) }
}

// A reached window holds an override, a judge's or a kept seat's existing pair until reset; any closed pool holds a
// side's.
pub(super) fn waiting_on_pool(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    let closing = super::closing::ending_turn(a);
    turn_pair(state, a, ctx).is_some_and(|c| {
        let retry = super::resets::retry(state, a, ctx, c.cli, &c.model);
        if a.not_before.is_some_and(|until| ctx.now < until) && retry.is_none() {
            return true;
        }
        let inspect = if closing { retry.is_some() } else { a.role == Role::Side || c.by != super::choice::ENGINE };
        if !inspect {
            return false;
        }
        let quote = pools::quote(state, ctx.now, ctx.claude_account, c.cli, &c.model, &Default::default(), retry);
        if a.role == Role::Side && !closing {
            return !quote.open;
        }
        quote.reached
    })
}

/// The next turn's seat on the chosen pair.
pub fn launching(state: &State, config: &Config, a: &Agent) -> Option<Seat> {
    let at = standing(state, a);
    with(config, a, next(config, a, at))
}

fn setting_of(s: Seat) -> Setting {
    Setting { model: ModelChoice { cli: s.cli, model: s.model, label: s.label }, effort: s.effort }
}

/// Its session's model and effort, as the view shows them.
pub fn setting(config: &Config, a: &Agent) -> Option<Setting> {
    with(config, a, a.choice.as_ref()).map(setting_of)
}

/// A queued pair for the next turn, including the first pick of an unstarted seat.
pub fn pending(state: &State, config: &Config, a: &Agent) -> Option<Setting> {
    let at = standing(state, a);
    with(config, a, a.pending.as_ref().filter(|c| offered(config, a, at, c))).map(setting_of)
}

// A spawn can set a model choice before there is a session to replace; a model changes in its session (fac-637).
fn switches(a: &Agent, cli: Cli) -> bool {
    a.choice.as_ref().is_some_and(|c| c.cli != cli)
}

/// A switch at launch that gives the room one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Switch {
    pub from: Seat,
    pub to: Seat,
}

/// Records the next turn's selection, retained across config changes. A CLI change starts a fresh session.
pub(super) fn launch(state: &State, config: &Config, a: &mut Agent, now: i64) -> Option<Switch> {
    let at = standing(state, a);
    let to = launching(state, config, a)?;
    let from = switches(a, to.cli).then(|| seat(config, a)).flatten();
    let by = next(config, a, at)?.by.clone();
    a.pending = None;
    a.choice = Some(Choice { cli: to.cli, model: to.model.clone(), effort: to.effort, by: by.clone() });
    let from = from?;
    if a.session.is_some() || a.session_started {
        let replaces = a.session.clone().or_else(|| a.fresh.as_ref().and_then(|f| f.replaces.clone()));
        super::fresh::replace(state, a, Fresh { replaces, by, at: now, pending: false, vendor: Some(to.cli) });
    }
    Some(Switch { from, to })
}

// The room's line for a switch, in its card's room or its own place: the conversation before it stays where it is.
fn switched(key: &AgentKey, s: &Switch, card: bool) -> String {
    let side = |x: &Seat| format!("{} ({}, {})", cli_name(x.cli), x.label, x.effort.as_str());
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
    let text = switched(key, s, card.is_some());
    p.post(&place, Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
    p.journal(
        "pick.switch",
        card.as_ref().map(|c| c.as_str()),
        json!({"agent": key.as_str(), "to": s.to.cli.as_str()}),
    );
}

/// A CLI's name in prose.
pub(super) fn cli_name(cli: Cli) -> &'static str {
    match cli {
        Cli::Claude => "Claude",
        Cli::Codex => "Codex",
        Cli::Agy => "agy",
    }
}

// The model named, on the CLI named if any: exactly one, else why not.
fn model_of(
    config: &Config,
    a: &Agent,
    at: Option<ReviewKind>,
    want: &str,
    cli: Option<&str>,
) -> Result<ModelChoice, String> {
    let cli = match cli.map(str::trim) {
        None => None,
        Some(w) => Some(Cli::parse(w).ok_or_else(|| format!("`{w}` isn't a CLI: claude, codex or agy"))?),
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
            let ids: Vec<&str> = alias.iter().map(|m| m.model.as_str()).collect();
            return Err(format!("`{want}` names several models: name one by its id, {}", ids.join(" or ")));
        }
        found = alias;
    }
    if found.is_empty()
        && let Some(e) = withheld(a, want, cli)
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
            format!("seats run `{want}` on more than one CLI: name its CLI, `--cli claude`, `codex` or `agy`")
        }),
    }
}

// A known model missing from the offers cannot keep this seat's wall.
fn withheld(a: &Agent, want: &str, cli: Option<Cli>) -> Option<String> {
    let word = |m: &ModelChoice| m.label.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(want));
    choices()
        .any(|m| cli.is_none_or(|c| m.cli == c) && (m.model == want || word(&m)))
        .then(|| format!("`{}` runs unwalled, its deny list Claude Code's alone: choose a Claude model", a.key))
}

const OPERATOR_EFFORTS: &str = "low, medium, high, xhigh or max";

fn selection(
    config: &Config,
    a: &Agent,
    at: Option<ReviewKind>,
    model: Option<&str>,
    effort: Option<&str>,
    cli: Option<&str>,
) -> Result<Setting, String> {
    let now = next(config, a, at);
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
        let valid = list.split_last().map_or_else(String::new, |(l, r)| format!("{} or {l}", r.join(", ")));
        return Err(format!("{} takes no `{}`: name an effort, {valid}", m.label, effort.as_str()));
    }
    Ok(Setting { model: m, effort })
}

pub(crate) fn apply_pick(a: &mut Agent, choice: Choice) {
    let same = a.choice.as_mut().is_some_and(|c| {
        if (c.cli, &c.model, c.effort) != (choice.cli, &choice.model, choice.effort) {
            return false;
        }
        c.by.clone_from(&choice.by);
        true
    });
    a.pending = (!same).then_some(choice);
}

/// Queues a pick for the agent's next turn. Picking its current selection records who picked it and
/// clears any pending pick.
pub(super) fn pick(state: &State, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Pick { agent: name, model, effort, cli } = cmd else { return Decision::default() };
    let name = name.trim();
    if name.is_empty() || (model.is_none() && effort.is_none()) {
        return Decision::refused("name the agent and a model, an effort or both: `pick ex-550/foreman --effort high`");
    }
    let key = if name.contains('/') { AgentKey::new(name) } else { AgentKey::new(format!("{MAIN}/{name}")) };
    let Some(agent) = state.agents.get(&key) else { return Decision::refused(format!("no agent `{key}`")) };
    let at = standing(state, agent);
    let (model, effort, cli) = (model.as_deref(), effort.as_deref(), cli.as_deref());
    let Setting { model: m, effort } = match selection(ctx.config, agent, at, model, effort, cli) {
        Ok(s) => s,
        Err(e) => return Decision::refused(e),
    };
    let open = pools::open(state, ctx, m.cli, &m.model);
    let mut a = agent.clone();
    apply_pick(&mut a, Choice { cli: m.cli, model: m.model.clone(), effort, by: "operator".into() });
    if open && a.retiring.is_none() && matches!(a.status, AgentStatus::Waiting { .. }) {
        a.status = AgentStatus::Idle;
        a.not_before = None;
    }
    let fresh = a.pending.is_some() && agent.choice.as_ref().is_some_and(|c| c.cli != m.cli);
    let body = json!({"agent": key.as_str(), "cli": m.cli.as_str(), "model": m.model, "effort": effort.as_str(),
                      "pending": a.pending.is_some(), "fresh": fresh});
    let mut d = Decision::ok(json!({"pick": body.clone()}));
    d.journal("pick", places::card_of(state, &a.place).as_ref().map(|c| c.as_str()), body);
    let mut p = Poster::for_ctx(state, ctx);
    super::foremen::put_picked(&mut p, a);
    p.finish(&mut d);
    d
}
