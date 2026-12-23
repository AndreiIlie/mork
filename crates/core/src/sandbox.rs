//! A pilot card's Docker Sandbox: the one place it takes, what follows each step of making it, and its removal
//! once the card has ended.

use mork_types::action::ActionWhat;
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::SandboxConfig;
use mork_types::sandbox::{Phase, Sandbox, Step, Vm};
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision, Intent};
use crate::post::Poster;
use crate::state::{Change, State};

fn settings<'a>(project: &str, mode: Mode, ctx: Ctx<'a>) -> Option<&'a SandboxConfig> {
    ctx.config.projects.get(project).filter(|_| mode == Mode::Full)?.sandbox.as_ref()
}

/// Whether a run of `mode` in `project` has its builder in a sandbox.
pub(crate) fn selected(project: &str, mode: Mode, ctx: Ctx<'_>) -> bool {
    settings(project, mode, ctx).is_some()
}

/// Refuses a run that needs a sandbox while another card, or this one's last run, still holds it.
pub(crate) fn room(state: &State, project: &str, mode: Mode, ctx: Ctx<'_>) -> Result<(), String> {
    let Some(held) = state.sandboxes.values().next().filter(|_| selected(project, mode, ctx)) else { return Ok(()) };
    let now = if held.phase == Phase::Retiring { "is still being removed" } else { "exists" };
    Err(format!("the pilot has one sandbox at a time, and {}'s {now}: start this card once it is gone", held.card))
}

/// Takes the sandbox's place and port for a starting run, in the start's own decision.
pub(crate) fn reserve(p: &mut Poster<'_>, c: &Card, ctx: Ctx<'_>) -> Result<(), String> {
    let Some(set) = settings(&c.project, c.mode, ctx) else { return Ok(()) };
    let port = crate::lifecycle::start::port(p, ctx).ok_or_else(|| {
        format!("no port of [mork] port_range {} is free for the sandbox", ctx.config.mork.port_range)
    })?;
    let sandbox = Sandbox {
        card: c.id.clone(),
        run: c.run,
        project: c.project.clone(),
        cpus: set.cpus,
        memory: set.memory.clone(),
        port,
        base: None,
        phase: Phase::Creating,
        vm: None,
    };
    let data = json!({"run": c.run, "port": port, "cpus": set.cpus, "memory": set.memory});
    p.journal("sandbox.reserved", Some(c.id.as_str()), data);
    put(p, sandbox);
    Ok(())
}

fn put(p: &mut Poster<'_>, s: Sandbox) {
    p.other.push(Change::PutSandbox(Box::new(s)));
}

// The record as this decision has it so far.
fn current(p: &Poster<'_>, card: &CardId) -> Option<Sandbox> {
    let pending = p.other.iter().rev().find_map(|c| {
        if let Change::PutSandbox(s) = c {
            (s.card == *card).then(|| Some((**s).clone()))
        } else {
            matches!(c, Change::RemoveSandbox { card: gone } if gone == card).then_some(None)
        }
    });
    pending.unwrap_or_else(|| p.state.sandboxes.get(card).cloned())
}

/// The commit the sandbox's clone starts at, known since the fetch.
pub(crate) fn based(p: &mut Poster<'_>, card: &CardId, at: &Sha) {
    if let Some(s) = current(p, card) {
        put(p, Sandbox { base: Some(at.clone()), ..s });
    }
}

/// Whether a starting card still waits for its sandbox, whose first step is then owed.
pub(crate) fn awaited(p: &mut Poster<'_>, card: &CardId) -> bool {
    let waits = current(p, card).is_some_and(|s| s.phase == Phase::Creating);
    if waits {
        p.intent(Intent::StartJob { purpose: Purpose::Sandbox { card: card.clone(), step: Step::Create } });
    }
    waits
}

/// The engine chose a new sandbox's name, key and source folder: saved before Docker is asked for anything.
pub(crate) fn named(state: &State, card: &CardId, vm: &Vm) -> Decision {
    let mut d = Decision::default();
    if let Some(s) = state.sandboxes.get(card).filter(|s| s.phase == Phase::Creating && s.vm.is_none()) {
        d.changes.push(Change::PutSandbox(Box::new(Sandbox { vm: Some(vm.clone()), ..s.clone() })));
        d.journal("sandbox.named", Some(card.as_str()), json!({"name": vm.name}));
    }
    d
}

/// Keeps what a step found of the sandbox, whatever became of its card meanwhile.
pub(crate) fn note(p: &mut Poster<'_>, card: &CardId, step: Step, v: &Value) {
    let Some(mut s) = current(p, card) else { return };
    let name = s.vm.as_ref().map(|vm| vm.name.clone());
    // Docker's ID stays in the record: the journal tells only what the step did.
    let (kind, data) = match step {
        Step::Create if v["foreign"] == true => {
            s.vm = None;
            ("sandbox.foreign", json!({"name": name}))
        }
        Step::Create => {
            if let Some(vm) = s.vm.as_mut() {
                vm.id = v["id"].as_str().map(str::to_owned);
            }
            ("sandbox.created", json!({"name": name, "adopted": v["adopted"]}))
        }
        Step::Start => {
            if s.phase == Phase::Creating {
                s.phase = Phase::Live;
            }
            ("sandbox.live", json!({"name": name, "started": v["started"]}))
        }
    };
    p.journal(kind, Some(card.as_str()), data);
    put(p, s);
}

/// What follows a live card's finished step: the next one, or the card's own start going on.
pub(crate) fn stepped(p: &mut Poster<'_>, mut card: Card, step: Step, ctx: Ctx<'_>) {
    let Some(s) = current(p, &card.id) else { return };
    let next = match step {
        Step::Create if s.vm.is_none() => Step::Create,
        Step::Create => Step::Start,
        Step::Start if card.stage == Stage::Starting => return crate::lifecycle::start::made(p, card, ctx),
        Step::Start => return,
    };
    let purpose = Purpose::Sandbox { card: card.id.clone(), step: next };
    if card.paused {
        card.failed_job = Some(purpose);
        p.put_card(card);
    } else {
        p.intent(Intent::StartJob { purpose });
    }
}

fn working(p: &Poster<'_>, card: &CardId) -> bool {
    let of = |w: &Purpose| matches!(w, Purpose::Sandbox { card: c, .. } if c == card);
    p.state.owed_work.values().any(of)
        || p.state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(of))
}

fn serves(p: &Poster<'_>, s: &Sandbox) -> bool {
    p.card(&s.card).is_some_and(|c| c.stage.is_live() && c.run == s.run)
}

/// The engine started: each live sandbox is compared again, and started where Docker's restart stopped it.
pub(crate) fn started(p: &mut Poster<'_>) {
    let live: Vec<CardId> = p
        .state
        .sandboxes
        .values()
        .filter(|s| s.phase == Phase::Live && serves(p, s) && !working(p, &s.card))
        // An unanswered ask about its last comparison waits for the operator's `resume`.
        .filter(|s| !p.card(&s.card).is_some_and(|c| matches!(c.failed_job, Some(Purpose::Sandbox { .. }))))
        .map(|s| s.card.clone())
        .collect();
    for card in live {
        p.intent(Intent::StartJob { purpose: Purpose::Sandbox { card, step: Step::Start } });
    }
}

/// Retires the sandbox of a card that has ended, once no step of its making is under way.
pub(crate) fn retire(p: &mut Poster<'_>) {
    let ended: Vec<Sandbox> = p
        .state
        .sandboxes
        .values()
        .filter(|s| s.phase != Phase::Retiring && !serves(p, s) && !working(p, &s.card))
        .cloned()
        .collect();
    for s in ended {
        let Some(vm) = s.vm.clone() else {
            forget(p, &s.card, json!({"found": false}));
            continue;
        };
        let card = s.card.clone();
        put(p, Sandbox { phase: Phase::Retiring, ..s });
        p.act(ActionWhat::RemoveSandbox { card, name: vm.name, source: vm.source, id: vm.id });
    }
}

fn forget(p: &mut Poster<'_>, card: &CardId, data: Value) {
    p.journal("sandbox.removed", Some(card.as_str()), data);
    p.other.push(Change::RemoveSandbox { card: card.clone() });
}

/// Its removal ended, by Mork or by the operator's word: the place is free.
pub(crate) fn removed(p: &mut Poster<'_>, what: &ActionWhat, how: &Value) {
    if let ActionWhat::RemoveSandbox { card, name, .. } = what
        && current(p, card).is_some_and(|s| s.vm.is_some_and(|vm| vm.name == *name))
    {
        forget(p, card, json!({"name": name, "result": how}));
    }
}

/// Why `config` can't replace the running one: it drops or changes a living sandbox's section.
pub fn config_refusal(state: &State, config: &mork_types::config::Config) -> Option<String> {
    let s = state.sandboxes.values().next()?;
    let set = config.projects.get(&s.project).and_then(|p| p.sandbox.as_ref());
    let same = set.is_some_and(|c| c.cpus == s.cpus && c.memory == s.memory);
    (!same).then(|| {
        format!(
            "{}'s sandbox still exists, and mork.toml no longer has [projects.{}.sandbox] with cpus = {} and memory = \
             \"{}\": put it back, or finish the card first",
            s.card, s.project, s.cpus, s.memory
        )
    })
}
