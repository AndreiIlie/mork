//! The Docker containers of a card's seats: which cards may start in such a project, which seat waits for its container,
//! and what its Mini-Mork's words change.

use std::collections::BTreeMap;

use mork_types::card::Card;
use mork_types::config::{Cli, Ports};
use mork_types::container::{Container, Phase};
use mork_types::mini::Said;
use mork_types::state::{Agent, Fresh, MessageKind, Sender};
use mork_types::{AgentKey, Command};
use serde_json::{Value, json};

use crate::agents::turns;
use crate::decide::{Ctx, Decision};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::sandbox::{HostOnly, host_only};
use crate::state::{Change, State};

pub mod clones;
mod keep;
pub mod rounds;
pub mod runs;
pub mod verify;
mod words;

pub use keep::upgrade_discardable;
pub(crate) use keep::{anew, carry, has_kept, held, removed, resumed, retire, settled, started};
use keep::{hold, on_failed};
pub use words::NO_SLOT;
pub(crate) use words::section;

/// Whether the project's new cards run their seats in containers.
pub(crate) fn selected(project: &str, ctx: Ctx<'_>) -> bool {
    ctx.config.projects.get(project).is_some_and(|p| p.container.is_some())
}

/// Whether a CLI of a container's image can be signed in there by this host's Mork.
pub(crate) fn runs(cli: Cli) -> bool {
    matches!(cli, Cli::Claude | Cli::Codex)
}

/// Whether the place the seat's turns run in takes the CLI, in a decision that may be starting its card.
pub(crate) fn takes(p: &Poster<'_>, card: Option<&Card>, a: &Agent, cli: Cli) -> bool {
    let sandboxed = card.is_some_and(|c| crate::sandbox::holds_seat(p, &c.id, a));
    let contained = card.is_some_and(|c| c.contained);
    (cli == Cli::Claude || !sandboxed) && (runs(cli) || !contained)
}

/// Whether the seat's turns run in a container of its own, made or not.
pub fn holds(state: &State, a: &Agent) -> bool {
    card_of(state, &a.place).and_then(|c| state.cards.get(&c)).is_some_and(|c| c.contained)
}

/// The container of the seat in its card's present run, while it isn't being removed.
pub fn of_seat<'a>(state: &'a State, a: &Agent) -> Option<&'a Container> {
    let run = state.cards.get(&card_of(state, &a.place)?)?.run;
    state.containers.values().find(|c| c.agent == a.key && c.run == run && c.phase != Phase::Retiring)
}

/// Whether the container was checked and may be used.
pub fn is_up(c: &Container) -> bool {
    c.phase == Phase::Live && c.up
}

fn down(state: &State, a: &Agent) -> bool {
    holds(state, a) && !of_seat(state, a).is_some_and(is_up)
}

/// Whether the seat's turn waits for its container, for its clone there, or for Mork's own work in it.
pub(crate) fn unready(state: &State, a: &Agent) -> bool {
    down(state, a) || clones::waits(state, a)
}

/// Whether Docker no longer has the seat's container: only `resume` replaces it, so until then no turn runs.
pub(crate) fn gone(state: &State, a: &Agent) -> bool {
    of_seat(state, a).is_some_and(|c| c.phase == Phase::Gone)
}

/// The seat a request from the container of this name speaks for, while the container is in use.
pub fn speaker<'a>(state: &'a State, name: &str) -> Option<&'a AgentKey> {
    let c = state.containers.get(name).filter(|c| c.phase == Phase::Live)?;
    state.agents.get(&c.agent).map(|a| &a.key)
}

/// Why a command can't come from a container, and what to do instead.
pub fn refused_inside(cmd: &Command) -> Option<&'static str> {
    Some(match host_only(cmd)? {
        // Whose it is decides, as on the host.
        HostOnly::Preview => return None,
        HostOnly::Slot => NO_SLOT,
        HostOnly::Watch => "`watch` doesn't reach a container: ask again with `status` or `history`",
        HostOnly::Images => {
            "images don't leave a container yet: send the message without them and describe what they show"
        }
        HostOnly::CopyFile => "`file.get` can't copy a file into a container: read it with `file.cat` or `file.tail`",
        HostOnly::Builds => {
            "Mork's own builds aren't a container's to make, pin or load: ask the project's orchestrator"
        }
    })
}

/// What a turn in a container is told beside its request: a restart since its last turn, and images it can't see.
pub(crate) fn turn_line(state: &State, a: &Agent, images: usize) -> Option<String> {
    let c = of_seat(state, a)?;
    let mut out = if c.restarted { crate::sandbox::restarted("container") } else { String::new() };
    out.push_str(&clones::given_line(state, a, c));
    out.push_str(&crate::sandbox::unshown("container", images));
    Some(out)
}

/// A turn begins in the container: what it was told of a restart is said.
pub(crate) fn launched(p: &mut Poster<'_>, a: &Agent) {
    if let Some(c) = of_seat(p.state, a).filter(|c| c.restarted).cloned() {
        put(p, Container { restarted: false, ..c });
    }
}

/// What the engine does next for a seat whose turn, or whose clone's work, waits for its container alone, or for a
/// candidate whose run does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// It has none: the engine names one under this key.
    Name(AgentKey),
    /// The one of this name is to be made, checked or started.
    Ready(String),
    /// The one of this name is to be stopped without removing it, then its Mini-Mork ends.
    Stop(String),
}

/// Every such step due now.
pub fn wants(state: &State, ctx: Ctx<'_>) -> Vec<Want> {
    if !state.cards.values().any(|c| c.contained) {
        return Vec::new();
    }
    let next = |a: &Agent| match of_seat(state, a) {
        // One that couldn't be named holds its seat until `resume`, whatever work of Mork's is owed there.
        None => (!a.paused).then(|| Want::Name(a.key.clone())),
        Some(c) => (c.phase != Phase::Gone).then(|| Want::Ready(c.name.clone())),
    };
    let seats = turns::wanted(state, ctx).chain(clones::owed_seats(state)).chain(rounds::asking(state));
    let seats: BTreeMap<&AgentKey, &Agent> = seats.map(|a| (&a.key, a)).collect();
    let mut out: Vec<Want> =
        seats.into_values().filter(|a| down(state, a)).filter_map(next).chain(verify::wants(state)).collect();
    for c in state.containers.values().filter(|c| c.phase == Phase::Stopping) {
        if !out.iter().any(|w| matches!(w, Want::Ready(n) if *n == c.name)) {
            out.push(Want::Stop(c.name.clone()));
        }
    }
    out
}

fn put(p: &mut Poster<'_>, c: Container) {
    p.other.push(Change::PutContainer(Box::new(c)));
}

/// The engine chose a container's name and found its Docker, or found none: saved before Docker is asked for anything.
pub(crate) fn named(state: &State, key: &AgentKey, made: &Result<(String, String), String>, ctx: Ctx<'_>) -> Decision {
    let mut p = Poster::for_ctx(state, ctx);
    let mut d = Decision::default();
    if let Some((card, tag)) = verify::unnamed(state, key) {
        match settings(card, made, ctx) {
            Err(words) => verify::held(&mut p, &card.id, tag, &words),
            Ok(set) => create(&mut p, card, key, set, Some(tag), ctx),
        }
        p.finish(&mut d);
        return d;
    }
    let Some(a) = state.agents.get(key).filter(|a| holds(state, a) && of_seat(state, a).is_none()) else { return d };
    let Some(card) = card_of(state, &a.place).and_then(|c| state.cards.get(&c)) else { return d };
    match settings(card, made, ctx) {
        Err(words) => hold(&mut p, a.clone(), &words),
        Ok(set) => {
            // Its session was in the container this one replaces.
            if a.session_started {
                let mut a = a.clone();
                let by = Sender::Engine.label();
                let f = Fresh { replaces: a.session.clone(), by, at: ctx.now, pending: false, vendor: None };
                crate::agents::fresh::replace(state, &mut a, f);
                p.put_agent(a);
            }
            create(&mut p, card, key, set, None, ctx);
        }
    }
    p.finish(&mut d);
    d
}

// What a new container is made with: its name, its Docker and its image as the project's section names it.
type Made = ((String, String), String);

fn settings(card: &Card, made: &Result<(String, String), String>, ctx: Ctx<'_>) -> Result<Made, String> {
    let set = ctx.config.projects.get(&card.project).and_then(|x| x.container.as_ref());
    let section = || format!("mork.toml no longer has [projects.{}.container], which names its image", card.project);
    made.clone().and_then(|m| set.map(|s| (m, s.image.clone())).ok_or_else(section))
}

fn create(p: &mut Poster<'_>, card: &Card, key: &AgentKey, made: Made, candidate: Option<i64>, ctx: Ctx<'_>) {
    let ((name, docker), image) = made;
    let data = json!({"name": name, "agent": key, "run": card.run, "image": image});
    p.journal("container.named", Some(card.id.as_str()), data);
    let c = Container {
        name,
        agent: key.clone(),
        card: card.id.clone(),
        run: card.run,
        project: card.project.clone(),
        docker,
        image,
        host_ports: opened(card, key, candidate, ctx),
        image_id: None,
        id: None,
        protocol: None,
        phase: Phase::Creating,
        since: None,
        up: false,
        restarted: false,
        stands: None,
        given: None,
        round: None,
        candidate,
    };
    put(p, c);
}

// The project's ports on the container's loopback. The card's preview port leads its other seats to the preview, and stays
// free for the preview's own server in the builder's container.
fn opened(card: &Card, key: &AgentKey, candidate: Option<i64>, ctx: Ctx<'_>) -> Vec<Ports> {
    let given = ctx.config.projects.get(&card.project).map(|x| x.host_ports.clone()).unwrap_or_default();
    let Some(port) = card.port.filter(|_| candidate.is_none()) else { return given };
    let mut ports = Ports::without(&given, port);
    if *key != clones::builder(&card.id) {
        ports.push(Ports { from: port, to: port });
    }
    ports
}

/// Keeps what a container's Mini-Mork said of it.
pub(crate) fn said(state: &State, name: &str, said: &Said, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let Some(mut c) = state.containers.get(name).cloned() else { return d };
    let mut p = Poster::for_ctx(state, ctx);
    let card = c.card.clone();
    let tell = |p: &mut Poster<'_>, kind: &str, mut data: Value| {
        data["name"] = json!(name);
        p.journal(kind, Some(card.as_str()), data);
    };
    match said {
        // A Mini-Mork just started watches nothing yet, so the next turn has the container checked first.
        Said::Hello { protocol, .. } => (c.protocol, c.up) = (Some(*protocol), false),
        Said::Created { id, image_id, adopted } => {
            (c.id, c.image_id) = (Some(id.clone()), Some(image_id.clone()));
            tell(&mut p, "container.created", json!({"adopted": adopted}));
        }
        // A container being removed is of no more use to its seat.
        _ if c.phase == Phase::Retiring => return d,
        Said::Ready { started, since } if c.phase != Phase::Stopping => {
            c.restarted |= c.since.as_ref().is_some_and(|s| s != since);
            (c.phase, c.up, c.since) = (Phase::Live, true, Some(since.clone()));
            tell(&mut p, "container.live", json!({"started": started}));
        }
        Said::Ready { .. } => {}
        Said::Stopped => {
            c.up = false;
            tell(&mut p, "container.stopped", json!({}));
        }
        Said::Parked => {
            c.up = false;
            if c.phase == Phase::Stopping {
                c.phase = Phase::Stopped;
                tell(&mut p, "container.parked", json!({}));
            }
        }
        Said::Failed { words, gone } => {
            said_failed(&mut p, c, words, *gone);
            p.finish(&mut d);
            return d;
        }
        Said::Away { words } => {
            tell(&mut p, "container.away", json!({"words": words}));
            let text = format!(
                "{}'s turn can't be followed for now: {words}. It is neither settled nor run again, and Mork keeps trying.",
                c.agent
            );
            p.post(card.as_str(), Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
        }
        // A request is its caller's command, and a preview's news the engine's own: neither comes here.
        Said::Retired { .. } | Said::Asked { .. } | Said::PreviewUp { .. } | Said::PreviewDown { .. } => return d,
    }
    if state.containers.get(name) != Some(&c) {
        put(&mut p, c);
    }
    p.finish(&mut d);
    d
}

fn said_failed(p: &mut Poster<'_>, mut c: Container, words: &str, gone: bool) {
    let was = c.phase;
    c.up = false;
    if gone {
        c.phase = Phase::Gone;
    }
    p.journal("container.failed", Some(c.card.as_str()), json!({"name": c.name, "words": words, "gone": gone}));
    // A stop failure or an externally removed stopped container retires cleanly rather than pausing the seat.
    if was == Phase::Stopping || (was == Phase::Stopped && gone) {
        return keep::remove(p, c);
    }
    // Saved first: what was owed in it ends by what became of it.
    put(p, c.clone());
    on_failed(p, &c, words, gone);
}
