//! The Docker containers of a report card's seats: which cards may start in such a project, which seat waits for its
//! container, what its Mini-Mork's words change, and its removal once the seat or the run has ended.

use mork_types::action::ActionWhat;
use mork_types::ask::{AskKind, Color};
use mork_types::card::Card;
use mork_types::config::{Cli, Ports};
use mork_types::container::{Container, Phase};
use mork_types::mini::{Recorded, Said};
use mork_types::state::{Agent, AgentStatus, Fresh, MessageKind, Sender, Settlement};
use mork_types::{AgentKey, CardId, Command};
use serde_json::{Value, json};

use crate::agents::turns;
use crate::decide::{Ctx, Decision};
use crate::messages::asks::{self, Raise};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::sandbox::{HostOnly, host_only};
use crate::state::{Change, State};

/// Whether the project's seats run in containers, which only its report cards can yet.
pub(crate) fn selected(project: &str, ctx: Ctx<'_>) -> bool {
    ctx.config.projects.get(project).is_some_and(|p| p.container.is_some())
}

/// Why `what` can't start in the project, whose seats would need containers it can't have yet.
pub(crate) fn refusal(project: &str, what: &str, ctx: Ctx<'_>) -> Result<(), String> {
    if !selected(project, ctx) {
        return Ok(());
    }
    Err(format!(
        "{project} runs its seats in containers ([projects.{project}.container]), where only report cards run yet: {what} \
         can't start there, and nothing of it runs on the host instead"
    ))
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

/// Whether the seat's turn waits for its container.
pub(crate) fn unready(state: &State, a: &Agent) -> bool {
    holds(state, a) && !of_seat(state, a).is_some_and(|c| c.phase == Phase::Live && c.up)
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
        HostOnly::Slot => NO_SLOT,
        HostOnly::Watch => "`watch` doesn't reach a container: ask again with `status` or `history`",
        HostOnly::Preview => "a container has no preview: run the page's own server in it and look at it there",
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
    out.push_str(&crate::sandbox::unshown("container", images));
    Some(out)
}

/// A turn begins in the container: what it was told of a restart is said.
pub(crate) fn launched(p: &mut Poster<'_>, a: &Agent) {
    if let Some(c) = of_seat(p.state, a).filter(|c| c.restarted).cloned() {
        put(p, Container { restarted: false, ..c });
    }
}

/// How a container seat's place differs from the wall its manual describes.
pub(crate) fn section(state: &State, a: &Agent) -> String {
    if !holds(state, a) {
        return String::new();
    }
    let ports: Vec<String> =
        of_seat(state, a).map(|c| c.host_ports.iter().map(Ports::to_string).collect()).unwrap_or_default();
    let local = if ports.is_empty() {
        "The host's loopback ports are closed.\n".to_owned()
    } else {
        format!(
            "These ports of the host's own loopback are on `127.0.0.1` here, at the same numbers: {}. Name \
             `127.0.0.1`, not `localhost`. A connection closed at once means that nothing answers there, or that the \
             port was withdrawn or is one of Mork's own. The host's other loopback ports are closed.\n",
            ports.join(", ")
        )
    };
    format!("{PLACE}{local}{REST}")
}

const PLACE: &str = "\n## Your place: a Docker container\n\n\
You run in a container of your own, not in a wall: this section replaces the manual's \"Your wall\".\n\
The container and its files stay between your turns, `/tmp` included, until your seat ends. It was empty when it was \
made.\n\
Nothing of the host is here: not your card's clone or its `.git/mork/handoff/`, the shared `work/` folder, `/data`, \
your `io/` folder or your skills. Put what others need from you into your reply or a message.\n\
The container is on a network of its own. Every process in it, a script between your turns included, reaches the \
internet, the host's private network and the host's address on it, over IPv4 and with no list of allowed sites. \
Whatever a process here can read, it can send out. No other agent's container can be reached, and nothing outside \
reaches a server you start here.\n";

const REST: &str = "\
`mork ctl` and `mork manual` work as the manual says, also from a script between your turns. `mork test`, `watch`, \
previews and `door file.get` don't: run checks and tests directly.\n\
A background task of your own ends with your turn. To leave a script running, start it with \
`setsid nohup <command> > <log> 2>&1 < /dev/null &` and read its log in a later turn.\n\
Mork signs your CLI in for each turn and renews its login. Don't sign in or out here, and never print, copy or send \
the login file in `/run/mork/login`.\n\
You can't be shown images, and your replies and messages can carry none.\n";

/// What `mork test` is told in a container.
pub const NO_SLOT: &str = "a container takes no test slot: run the project's own checks and tests directly in it";

/// What the engine does next for a seat whose turn waits for its container alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// It has none: the engine names one.
    Name(AgentKey),
    /// The one of this name is to be made, checked or started.
    Ready(String),
}

/// Every such step due now.
pub fn wants(state: &State, ctx: Ctx<'_>) -> Vec<Want> {
    if !state.cards.values().any(|c| c.contained) {
        return Vec::new();
    }
    let next = |a: &Agent| match of_seat(state, a) {
        None => Some(Want::Name(a.key.clone())),
        Some(c) => (c.phase != Phase::Gone).then(|| Want::Ready(c.name.clone())),
    };
    turns::wanted(state, ctx).filter(|a| unready(state, a)).filter_map(next).collect()
}

fn put(p: &mut Poster<'_>, c: Container) {
    p.other.push(Change::PutContainer(Box::new(c)));
}

/// The engine chose a container's name and found its Docker, or found none: saved before Docker is asked for anything.
pub(crate) fn named(state: &State, key: &AgentKey, made: &Result<(String, String), String>, ctx: Ctx<'_>) -> Decision {
    let mut p = Poster::for_ctx(state, ctx);
    let mut d = Decision::default();
    let Some(a) = state.agents.get(key).filter(|a| holds(state, a) && of_seat(state, a).is_none()) else { return d };
    let Some(card) = card_of(state, &a.place).and_then(|c| state.cards.get(&c)) else { return d };
    let set = ctx.config.projects.get(&card.project).and_then(|x| x.container.as_ref());
    let section = || format!("mork.toml no longer has [projects.{}.container], which names its image", card.project);
    match made.clone().and_then(|m| set.map(|s| (m, s)).ok_or_else(section)) {
        Err(words) => hold(&mut p, a.clone(), &words),
        Ok(((name, docker), set)) => {
            // Its session was in the container this one replaces.
            if a.session_started {
                let mut a = a.clone();
                let by = Sender::Engine.label();
                let f = Fresh { replaces: a.session.clone(), by, at: ctx.now, pending: false, vendor: None };
                crate::agents::fresh::replace(state, &mut a, f);
                p.put_agent(a);
            }
            let data = json!({"name": name, "agent": key, "run": card.run, "image": set.image});
            p.journal("container.named", Some(card.id.as_str()), data);
            let c = Container {
                name,
                agent: key.clone(),
                card: card.id.clone(),
                run: card.run,
                project: card.project.clone(),
                docker,
                image: set.image.clone(),
                host_ports: ctx.config.projects.get(&card.project).map(|x| x.host_ports.clone()).unwrap_or_default(),
                image_id: None,
                id: None,
                protocol: None,
                phase: Phase::Creating,
                since: None,
                up: false,
                restarted: false,
            };
            put(&mut p, c);
        }
    }
    p.finish(&mut d);
    d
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
        Said::Ready { started, since } => {
            c.restarted |= c.since.as_ref().is_some_and(|s| s != since);
            (c.phase, c.up, c.since) = (Phase::Live, true, Some(since.clone()));
            tell(&mut p, "container.live", json!({"started": started}));
        }
        Said::Stopped => {
            c.up = false;
            tell(&mut p, "container.stopped", json!({}));
        }
        Said::Failed { words, gone } => {
            c.up = false;
            if *gone {
                c.phase = Phase::Gone;
            }
            tell(&mut p, "container.failed", json!({"words": words, "gone": gone}));
            on_failed(&mut p, &c, words, *gone);
        }
        Said::Away { words } => {
            tell(&mut p, "container.away", json!({"words": words}));
            let text = format!(
                "{}'s turn can't be followed for now: {words}. It is neither settled nor run again, and Mork keeps trying.",
                c.agent
            );
            p.post(card.as_str(), Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
        }
        // A request is its caller's command, and never comes here.
        Said::Retired { .. } | Said::Asked { .. } => return d,
    }
    if state.containers.get(name) != Some(&c) {
        put(&mut p, c);
    }
    p.finish(&mut d);
    d
}

fn waits(a: &Agent) -> bool {
    a.owed.is_some() && !matches!(a.status, AgentStatus::Working { .. } | AgentStatus::Cut)
}

fn lives_for(p: &Poster<'_>, a: &Agent, c: &Container) -> bool {
    a.retiring.is_none() && p.card(&c.card).is_some_and(|k| k.run == c.run && k.stage.is_live())
}

fn on_failed(p: &mut Poster<'_>, c: &Container, words: &str, gone: bool) {
    let Some(a) = p.agent(&c.agent) else { return };
    // A turn lost in it raises its own ask, and its end handles a gone container.
    if waits(&a) {
        hold(p, a, words);
    } else if gone && !matches!(a.status, AgentStatus::Working { .. }) && lives_for(p, &a, c) {
        let mut a = a;
        a.paused = true;
        if !matches!(a.status, AgentStatus::Cut) {
            gone_ask(p, &a, &c.name);
        }
        p.put_agent(a);
    }
}

fn gone_ask(p: &mut Poster<'_>, a: &Agent, name: &str) {
    let place = card_of(p.state, &a.place).map_or_else(|| a.place.to_string(), |c| c.to_string());
    let text = format!(
        "{}'s container {name} is gone from Docker. Nothing more runs until `resume --agent {}`, which makes a new \
         empty container and session.",
        a.key, a.key
    );
    let mut r = Raise::new(&place, AskKind::Error, Color::Red, text);
    r.agent = Some(a.key.clone());
    asks::raise(p, r);
}

/// A turn ended: if its container is gone from Docker, keep it paused behind a red ask until `resume`.
pub(crate) fn settled(p: &mut Poster<'_>, a: &mut Agent) {
    let Some(c) = of_seat(p.state, a).filter(|c| c.phase == Phase::Gone) else { return };
    if !lives_for(p, a, c) {
        return;
    }
    a.paused = true;
    if !matches!(a.status, AgentStatus::Cut) {
        gone_ask(p, a, &c.name);
    }
}

// The seat's turn stays owed behind a red ask until `resume`; a closing turn is given up.
fn hold(p: &mut Poster<'_>, a: Agent, words: &str) {
    if a.retiring.is_some() {
        let how = Settlement::Failed { words: words.to_owned() };
        return crate::agents::closing::settled(p, a, &how);
    }
    let text = format!(
        "{}'s container can't be used: {words}. Nothing of it runs on the host; `resume --agent {}` tries again.",
        a.key, a.key
    );
    held(p, a, words, text);
}

/// Pauses a seat with its turn still owed, behind a red ask with `text`.
pub(crate) fn held(p: &mut Poster<'_>, mut a: Agent, words: &str, text: String) {
    let place = card_of(p.state, &a.place).map_or_else(|| a.place.to_string(), |c| c.to_string());
    let mut r = Raise::new(&place, AskKind::Error, Color::Red, text);
    r.agent = Some(a.key.clone());
    (a.status, a.paused) = (AgentStatus::Error { words: words.to_owned() }, true);
    p.put_agent(a);
    asks::raise(p, r);
}

/// The engine started: each container is checked again before its seat's next turn.
pub(crate) fn started(p: &mut Poster<'_>) {
    let up: Vec<Container> = p.state.containers.values().filter(|c| c.up).cloned().collect();
    for c in up {
        put(p, Container { up: false, ..c });
    }
}

/// `resume` frees the seat of a container gone from Docker: its asks are answered, and its next turn gets a new one.
pub(crate) fn resumed(p: &mut Poster<'_>, a: &Agent) {
    let Some(c) = of_seat(p.state, a).filter(|c| c.phase == Phase::Gone && !in_use(p.state, c)).cloned() else {
        return;
    };
    asks::close_of_agent(p, &a.key, &[AskKind::Error, AskKind::Cut]);
    remove(p, c);
}

fn in_use(state: &State, c: &Container) -> bool {
    state.jobs.values().any(|j| j.owner == c.agent && j.settled.is_none())
}

// Whether its seat may still have a turn in it, or waits for `resume` to replace it.
fn needed(p: &Poster<'_>, c: &Container) -> bool {
    if in_use(p.state, c) {
        return true;
    }
    let Some(a) = p.agent(&c.agent) else { return false };
    p.card(&c.card).is_some_and(|k| k.run == c.run && (k.stage.is_live() || a.retiring.is_some()))
}

/// Retires each container whose seat has ended, or whose run has, its closing turn over.
pub(crate) fn retire(p: &mut Poster<'_>) {
    let done: Vec<Container> =
        p.state.containers.values().filter(|c| c.phase != Phase::Retiring && !needed(p, c)).cloned().collect();
    for c in done {
        remove(p, c);
    }
}

fn remove(p: &mut Poster<'_>, c: Container) {
    let what = ActionWhat::RemoveContainer { card: c.card.clone(), name: c.name.clone(), recorded: Recorded::of(&c) };
    put(p, Container { phase: Phase::Retiring, up: false, ..c });
    p.act(what);
}

/// Its removal ended, by Mork or by the operator's word.
pub(crate) fn removed(p: &mut Poster<'_>, card: &CardId, name: &str, how: &Value) {
    if p.state.containers.contains_key(name) {
        p.journal("container.removed", Some(card.as_str()), json!({"name": name, "result": how}));
        p.other.push(Change::RemoveContainer { name: name.to_owned() });
    }
}
