//! A pilot card's Docker Sandbox: the one place it takes, what follows each step of making it, and its removal
//! once the card has ended.

use mork_types::action::ActionWhat;
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::SandboxConfig;
use mork_types::reply::Role;
use mork_types::sandbox::{Phase, Sandbox, Step, Vm};
use mork_types::state::{Agent, AgentStatus, Sender};
use mork_types::work::Purpose;
use mork_types::{CardId, Command, Sha};
use serde_json::{Value, json};

use crate::agents::{closing, turns};
use crate::decide::{Ctx, Decision, Intent};
use crate::messages::places::{Who, card_of};
use crate::post::Poster;
use crate::state::{Change, State};

pub(crate) mod work;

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
        relay: None,
        checked: false,
        restarted: false,
        clone: None,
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
            s.restarted |= s.phase == Phase::Live && v["started"] == true;
            // One made at Mork's start or the card's is too old by the time a turn wants it.
            s.checked = turns::wanted(p.state, p.ctx).any(|a| of_seat(p.state, a).is_some_and(|s| s.card == *card));
            if s.phase == Phase::Creating {
                s.phase = Phase::Live;
                s.relay = v["relay"].as_u64().and_then(|n| u32::try_from(n).ok());
            }
            ("sandbox.live", json!({"name": name, "started": v["started"], "relay": s.relay}))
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
        Step::Start if card.stage == Stage::Starting && !card.paused => {
            return crate::lifecycle::start::made(p, card, ctx);
        }
        Step::Start if card.stage == Stage::Starting => Step::Start,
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

fn turn_runs(state: &State, card: &CardId) -> bool {
    let of = |j: &mork_types::state::Job| j.spec.sandbox.as_ref().is_some_and(|s| s.card == *card);
    state.jobs.values().any(|j| j.settled.is_none() && of(j))
}

/// The sandbox a seat's turns run in: its card's builder's alone, in the room or in its DM.
pub fn of_seat<'a>(state: &'a State, a: &Agent) -> Option<&'a Sandbox> {
    card_of(state, &a.place).filter(|_| a.role == Role::Builder).and_then(|c| state.sandboxes.get(&c))
}

/// As [`of_seat`], for a seat of `card` in a decision that may be starting both.
pub(crate) fn holds_seat(p: &Poster<'_>, card: &CardId, a: &Agent) -> bool {
    a.role == Role::Builder && current(p, card).is_some()
}

/// Whether a seat's turn waits for its sandbox: for the check before each turn, or for the other turn in it. Any other
/// seat of the card waits while the clone it reads is made again.
pub(crate) fn unready(state: &State, a: &Agent) -> bool {
    match of_seat(state, a) {
        Some(s) => s.phase != Phase::Live || !s.checked || turn_runs(state, &s.card),
        None => a.retiring.is_none() && card_of(state, &a.place).is_some_and(|c| work::remaking(state, &c)),
    }
}

/// Has the sandbox of a turn that waits for nothing else compared, and started where Docker stopped it.
pub(crate) fn check(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let asked = |c: &Card| c.paused || matches!(c.failed_job, Some(Purpose::Sandbox { .. }));
    let owed = turns::wanted(p.state, ctx).filter_map(|a| Some((of_seat(p.state, a)?, closing::ending_turn(a))));
    let due: std::collections::BTreeSet<CardId> = owed
        .filter(|(s, _)| s.phase == Phase::Live && !s.checked)
        // An ended card's builder has its closing turn left, whatever held the card before.
        .filter(|(s, ends)| *ends || serves(p, s) && !p.card(&s.card).is_some_and(|c| asked(&c)))
        .map(|(s, _)| s)
        .filter(|s| !working(p, &s.card) && !turn_runs(p.state, &s.card))
        .map(|s| s.card.clone())
        .collect();
    for card in due {
        p.intent(Intent::StartJob { purpose: Purpose::Sandbox { card, step: Step::Start } });
    }
}

/// A turn begins in the sandbox: the next one needs a check of its own.
pub(crate) fn launched(p: &mut Poster<'_>, a: &Agent) {
    let Some(card) = of_seat(p.state, a).map(|s| s.card.clone()) else { return };
    if let Some(s) = current(p, &card) {
        put(p, Sandbox { checked: false, restarted: false, ..s });
    }
}

/// What a turn in a sandbox is told beside its request: a restart since its last turn, and images it can't see.
pub(crate) fn turn_line(state: &State, a: &Agent, images: usize) -> Option<String> {
    let s = of_seat(state, a)?;
    let mut out = String::new();
    if s.restarted {
        out.push_str(&restarted("sandbox"));
    }
    out.push_str(&unshown("sandbox", images));
    Some(out)
}

pub(crate) fn restarted(what: &str) -> String {
    format!(
        "Docker stopped your {what} since your last turn, and Mork started it again. Your files and session are as you \
         left them, and every script you had left running has ended.\n\n"
    )
}

pub(crate) fn unshown(what: &str, images: usize) -> String {
    if images == 0 {
        return String::new();
    }
    format!(
        "{images} image(s) came with this turn's news and can't be shown in a {what}: ask for a description if you need \
         one.\n\n"
    )
}

/// How a sandbox's builder's place differs from the wall its manual describes.
pub(crate) fn section(state: &State, a: &Agent) -> &'static str {
    if of_seat(state, a).is_some() { SECTION } else { "" }
}

const SECTION: &str = "\n## Your place: a Docker Sandbox\n\n\
You run in a virtual machine of your own, not in a wall: this section replaces the manual's \"Your wall\".\n\
The machine and everything in it stay between your turns, `/tmp` included, until your card ends.\n\
Your card's clone is the folder you start in, and nothing of the host is writable from here.\n\
Before your plan's approval you can write here, but Mork takes nothing from it: write no code until then.\n\
After each later turn Mork reads the clone's status and takes what you committed to the host, where the checks and the \
review run.\n\
`origin/<base>` stays as it was when this machine was made: a base that moves holds your card with an ask of its own.\n\
The card's shared `work/` folder isn't here: have a researcher put what you need into its message.\n\
`mork ctl` works as the manual says, also from a script between your turns. `mork test`, `watch`, previews and \
`door file.get` don't: run the project's own checks and tests directly.\n\
A background task of your own ends with your turn. To leave a script running, start it with \
`setsid nohup <command> > <log> 2>&1 < /dev/null &` and read its log in a later turn.\n\
You can't be shown images, and your replies and messages can carry none.\n";

/// Retires the sandbox of a card that has ended, once no step of its making is under way and its builder is done.
pub(crate) fn retire(p: &mut Poster<'_>) {
    let ended: Vec<Sandbox> = p
        .state
        .sandboxes
        .values()
        .filter(|s| s.phase != Phase::Retiring && !serves(p, s) && !working(p, &s.card))
        .filter(|s| !turn_runs(p.state, &s.card) && !work::busy(p.state, &s.card))
        .cloned()
        .collect();
    for s in ended {
        let Some(vm) = s.vm.clone() else {
            forget(p, &s.card, json!({"found": false}));
            continue;
        };
        let (card, save) = (s.card.clone(), s.phase == Phase::Live);
        put(p, Sandbox { phase: Phase::Retiring, ..s });
        p.act(ActionWhat::RemoveSandbox { card, name: vm.name, source: vm.source, id: vm.id, save });
    }
}

fn forget(p: &mut Poster<'_>, card: &CardId, data: Value) {
    p.journal("sandbox.removed", Some(card.as_str()), data);
    p.other.push(Change::RemoveSandbox { card: card.clone() });
}

/// Its removal ended, by Mork or by the operator's word: the place is free.
pub(crate) fn removed(p: &mut Poster<'_>, what: &ActionWhat, how: &Value) {
    if let ActionWhat::RemoveSandbox { card, name, .. } = what
        && let Some(s) = current(p, card).filter(|s| s.vm.as_ref().is_some_and(|vm| vm.name == *name))
    {
        crate::memory::handed_off(p, card, s.run, how);
        let mut result = how.clone();
        if let Some(kept) = result.get_mut("handoff") {
            *kept = json!(kept["files"].as_array().map_or(0, Vec::len));
        }
        forget(p, card, json!({"name": name, "result": result}));
    }
}

/// The sandbox whose relay the host answers: a named one that isn't being removed.
pub fn relayed(state: &State) -> Option<(&Sandbox, &Vm)> {
    state.sandboxes.values().filter(|s| s.phase != Phase::Retiring).find_map(|s| Some((s, s.vm.as_ref()?)))
}

/// What only the host can do for a seat: a command for it is refused in a sandbox and in a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostOnly {
    Slot,
    Watch,
    Preview,
    Images,
    CopyFile,
    Builds,
}

pub(crate) fn host_only(cmd: &Command) -> Option<HostOnly> {
    if matches!(cmd, Command::TestLease { .. } | Command::TestResume { .. } | Command::TestDone { .. }) {
        Some(HostOnly::Slot)
    } else if matches!(cmd, Command::Watch { .. }) {
        Some(HostOnly::Watch)
    } else if matches!(cmd, Command::Preview { .. } | Command::Demo { .. }) {
        Some(HostOnly::Preview)
    } else if matches!(cmd, Command::Say { images: Some(images), .. } if !images.is_empty()) {
        Some(HostOnly::Images)
    } else if matches!(cmd, Command::Door { op, .. } if op == "file.get") {
        Some(HostOnly::CopyFile)
    } else if matches!(cmd, Command::Build { .. } | Command::Pin { .. } | Command::Reload { .. }) {
        Some(HostOnly::Builds)
    } else {
        None
    }
}

/// Why a command can't come from a sandbox in the pilot, and what to do instead.
pub fn refused_in_vm(cmd: &Command) -> Option<&'static str> {
    Some(match host_only(cmd)? {
        HostOnly::Slot => NO_SLOT,
        HostOnly::Watch => "`watch` doesn't reach a sandbox: ask again with `status` or `history`",
        HostOnly::Preview => "a sandbox has no preview: run the page's own server in the VM and look at it there",
        HostOnly::Images => {
            "images don't leave a sandbox yet: send the message without them and describe what they show"
        }
        HostOnly::CopyFile => "`file.get` can't copy a file into a sandbox: read it with `file.cat` or `file.tail`",
        HostOnly::Builds => "Mork's own builds aren't a sandbox's to make, pin or load: ask the project's orchestrator",
    })
}

/// What `mork test` is told in a sandbox.
pub const NO_SLOT: &str = "a sandbox takes no test slot: run the project's own checks and tests directly in the VM, and \
                           verification runs them again on the host";

/// Whether a message only waits as news: a script in a sandbox or a container wrote to its own seat, which was
/// stopped, failed or paused, and only another's word starts that one again. One cut waits for its `resume` anyway.
pub(crate) fn only_news(state: &State, from: &Sender, who: &Who) -> bool {
    let Some(a) = state.agents.get(&who.key).filter(|a| matches!(from, Sender::Agent(k) if *k == a.key)) else {
        return false;
    };
    let boxed = |c: &CardId| state.sandboxes.contains_key(c) || crate::container::holds(state, a);
    let card = card_of(state, &a.place).filter(boxed);
    let paused = a.paused || card.as_ref().and_then(|c| state.cards.get(c)).is_some_and(|c| c.paused);
    card.is_some() && (paused || matches!(a.status, AgentStatus::Error { .. } | AgentStatus::Stopped))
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
