//! A full card's preview worker (fac-196): it runs only once the operator turned it on, with `preview` or `demo` (fac-222),
//! and its builder may restart it while on (fac-348); the engine runs the worker, this records the call.

use mork_types::CardId;
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::Config;
use mork_types::container::{Container, Phase};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Sender, Settlement};
use mork_types::work::Purpose;
use serde_json::json;

use crate::container::{clones, of_seat};
use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::State;

/// The worker's output, in the clone where git doesn't see it and its seats can read it.
pub const LOG: &str = ".git/mork-preview.log";

/// What `preview` asks of a card's worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

impl Action {
    /// `start`, `stop` or `restart`; none restarts it, which starts it when it doesn't run.
    pub fn parse(word: Option<&str>) -> Result<Self, String> {
        match word {
            Some("start") => Ok(Self::Start),
            Some("stop") => Ok(Self::Stop),
            Some("restart") | None => Ok(Self::Restart),
            Some(other) => Err(format!("`{other}` isn't a preview action: start, stop or restart")),
        }
    }
}

/// The project's preview command and the card's port, when the card
/// serves a preview: a live full card past `starting`, its clone made and installed.
pub fn serves<'a>(card: &Card, config: &'a Config) -> Option<(&'a str, u16)> {
    let project = config.projects.get(card.project.as_str())?;
    let command = project.preview.as_deref()?;
    let live = card.stage.is_live() && card.stage != Stage::Starting;
    (card.mode == Mode::Full && live).then_some(())?;
    Some((command, card.port?))
}

/// Every card whose preview should run, the operator having turned it on, with its command and port: those that run in
/// their builder's container (`contained`), or those that run on the host.
pub fn wanted<'a>(state: &State, config: &'a Config, contained: bool) -> Vec<(CardId, &'a str, u16)> {
    let on = state.cards.values().filter(|c| c.preview && clones::owns(c) == contained);
    on.filter_map(|c| serves(c, config).map(|(cmd, port)| (c.id.clone(), cmd, port))).collect()
}

/// The builder's container, once its card's preview can run there: its clone was made and installed, and nothing is
/// owed to make it whole.
pub fn place<'a>(state: &'a State, card: &Card, config: &Config) -> Result<&'a Container, String> {
    let key = clones::builder(&card.id);
    let c = state.agents.get(&key).and_then(|a| of_seat(state, a)).filter(|c| c.phase != Phase::Gone);
    let c = c.ok_or_else(|| format!("{key} has no container to serve a preview from"))?;
    let makes = |w: &Purpose| {
        let ours = w.card() == Some(&card.id) && w.contained_seat().as_ref() == Some(&key);
        ours && matches!(w, Purpose::Clone { .. } | Purpose::SeatClone { .. } | Purpose::Install { .. })
    };
    let runs = |j: &Job| j.settled.is_none() && j.purpose.as_ref().is_some_and(makes);
    if c.phase != Phase::Live
        || c.stands.is_none()
        || state.owed_work.values().any(makes)
        || state.jobs.values().any(runs)
        || waits_for_run(state, card, config, &c.name)
    {
        return Err(format!("{key}'s container has no clone ready to serve a preview from yet"));
    }
    Ok(c)
}

// A replacement clone skips its own `Install` while a candidate's run waits to install there first (`clones::made`).
fn waits_for_run(state: &State, card: &Card, config: &Config, container: &str) -> bool {
    let train = |w: &Purpose| clones::installs_in_clone(card, config, w);
    let waits = state.owed_work.values().any(train)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(train))
        || card.failed_job.as_ref().is_some_and(train);
    if !waits {
        return false;
    }
    let in_this = |j: &Job| j.spec.container.as_ref().is_some_and(|x| x.name == container);
    let cloned = |j: &Job| {
        in_this(j)
            && j.settled == Some(Settlement::Applied)
            && matches!(&j.purpose, Some(Purpose::SeatClone { at, .. }) if card.head.as_ref() == Some(at))
    };
    let installed = |j: &Job| {
        let install = matches!(j.purpose, Some(Purpose::Install { cloned: None, .. }));
        let ran = j.purpose.as_ref().is_some_and(train) && card.failed_job.as_ref() != j.purpose.as_ref();
        in_this(j) && j.settled == Some(Settlement::Applied) && (install || ran)
    };
    state.jobs.values().any(cloned) && !state.jobs.values().any(installed)
}

/// A card's preview link: its own host name, so its login cookie is its own (fac-222).
pub(crate) fn url(card: &CardId, port: u16) -> String {
    format!("http://{}.localhost:{port}/", card.as_str().to_lowercase())
}

// The card `preview` or `demo` (`demo`) names, when it serves a preview it may be asked of. A `stop` needs no container.
fn servable<'a>(state: &'a State, card: &str, config: &Config, demo: bool, stop: bool) -> Result<&'a Card, String> {
    let c = state.cards.get(&CardId::new(card)).ok_or_else(|| format!("no card {card}"))?;
    if config.projects.get(c.project.as_str()).and_then(|p| p.preview.as_ref()).is_none() {
        return Err(format!("{card}'s project `{}` names no `preview` command", c.project));
    }
    if serves(c, config).is_none() {
        let stage = c.stage.as_str();
        return Err(format!("{card} serves no preview: only a live full card does, once its clone is made ({stage})"));
    }
    if demo && c.stage == Stage::Brief {
        return Err(format!("{card} is at brief: nothing is built yet to demo"));
    }
    if clones::owns(c) && !stop {
        place(state, c, config)?;
    }
    Ok(c)
}

/// `preview <card> [action]`, or `demo <card>` (`demo`), past the buzz: the operator's call, or its builder's restart of a
/// preview that is on, recorded on the card and said in its places, and a demo's reply asked of its builder.
pub(super) fn command(
    state: &State,
    from: &Sender,
    card: &CardId,
    action: Option<&str>,
    demo: bool,
    ctx: Ctx<'_>,
) -> Decision {
    let action = match Action::parse(action) {
        Ok(a) => a,
        Err(e) => return Decision::invalid(e),
    };
    let id = super::id_exact_or_lowercase(state, card);
    let mut c = match servable(state, id.as_str(), ctx.config, demo, action == Action::Stop) {
        Ok(c) => c.clone(),
        Err(e) => return Decision::refused(e),
    };
    let Some((_, port)) = serves(&c, ctx.config) else { return Decision::refused(format!("{id} has no port")) };
    let link = url(&c.id, port);
    // Past the buzz, anyone but the operator is the card's builder restarting it.
    let builder = *from != Sender::Operator;
    if builder && !c.preview {
        return Decision::refused(format!(
            "{id}'s preview is off: turning it on is the operator's, his /preview or /demo."
        ));
    }
    c.preview = action != Action::Stop;
    let mut p = Poster::for_ctx(state, ctx);
    if builder {
        let text = format!(
            "{id}/builder restarted {id}'s preview: it serves the clone's current code at {link}, its output in `{LOG}`."
        );
        crate::messages::announce::to_card(&mut p, &c.id, &format!("{id}/builder restarted the preview"), &text);
    } else if c.preview {
        let text = format!(
            "The operator turned {id}'s preview on: it serves the clone at {link}, its output in `{LOG}`. He may be looking at it."
        );
        crate::messages::announce::to_card(&mut p, &c.id, &format!("{id}'s preview is on"), &text);
    }
    if demo {
        let text = format!("The operator asked for a demo of {id} at {link}. {}", reply_request(&link));
        crate::messages::requests::ask_agent(&mut p, &c.id, Role::Builder, "Prepare a demo", &text);
    }
    p.journal("preview", Some(id.as_str()), json!({"on": c.preview, "demo": demo, "from": from}));
    p.put_card(c);
    let name = if demo { "demo" } else { "preview" };
    let mut d = Decision::ok(json!({ name: {"card": id, "on": action != Action::Stop, "url": link, "log": LOG} }));
    p.finish(&mut d);
    d
}

/// What a demo asks of the builder, its preview served at `link`.
pub(super) fn reply_request(link: &str) -> String {
    format!(
        "Put the direct link to the changed page on {link} and a brief reminder of the change in your flagged hand message. Skip the walkthrough. Use existing data when it shows the change. Create data only when the change needs it and no existing data shows it. You can use SQL, the server's API, or a browser on the preview."
    )
}

/// A card seat's line on its preview, at its session's start; none for a card that serves none.
pub fn line(state: &State, a: &Agent, config: &Config) -> Option<String> {
    let id = crate::messages::places::card_of(state, &a.place)?;
    let c = state.cards.get(&id)?;
    let project = config.projects.get(c.project.as_str())?;
    let command = project.preview.as_deref()?;
    let port = c.port.filter(|_| c.mode == Mode::Full)?;
    if clones::owns(c) {
        return Some(format!(
            "{id}'s preview runs only on the operator's call, his /preview or /demo in its room: Mork then runs `{command}` in the builder's container, in its clone, and he opens it at {}. While it is on, each container of {id}'s seats reaches it at `http://127.0.0.1:{port}/` (`MORK_PORT`); its output is in `{LOG}` of the builder's clone. The builder leaves that port free for it and has Git ignore what the command writes. No seat starts or stops it; you may suggest one to him. While it is on, its builder may restart it (`mork ctl preview {id} restart`) to serve the clone's current code.",
            url(&id, port)
        ));
    }
    Some(format!(
        "{id}'s preview runs only on the operator's call, his /preview or /demo in its room: the engine then runs `{command}` in its clone and serves it at {} (`MORK_PORT`), its output in `{LOG}`. No seat starts or stops it; you may suggest one to him. While it is on, its builder may restart it (`preview {id} restart`) to serve the clone's current code.",
        url(&id, port)
    ))
}
