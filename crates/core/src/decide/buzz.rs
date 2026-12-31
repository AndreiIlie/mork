//! Rejects commands whose sender lacks the required authority (fac-94, fac-95, fac-102).
//! All command entry points share this check so agents cannot bypass the operator's decisions.

use mork_types::Command;
use mork_types::action::ActionWhat;
use mork_types::memory::GENERAL;
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::state::Sender;
use mork_types::{AgentKey, CardId};

use crate::decide::Ctx;
use crate::lifecycle::{card_exact_or_lowercase, id_exact_or_lowercase};
use crate::state::State;

/// A buzzed command's decision: its refusal, which the journal records (3.6.4, M3.20).
pub fn buzzed(state: &State, from: &Sender, cmd: &Command, e: ErrorBody) -> crate::decide::Decision {
    let mut d = crate::decide::Decision::default();
    let card = if let Command::Merge { card } = cmd { Some(id_exact_or_lowercase(state, card)) } else { None };
    d.journal(
        "buzz",
        card.as_ref().map(|c| c.as_str()),
        serde_json::json!({"command": cmd.name(), "from": from, "words": e.message}),
    );
    d.answer = Some(Err(e));
    d
}

/// Whether a command is buzzed, and why; run on every command before its handler.
pub fn buzz(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Option<ErrorBody> {
    if matches!(cmd, Command::Config {} | Command::ConfigChange { .. } | Command::Tunnel { .. })
        && *from != Sender::Operator
    {
        return Some(ErrorBody::new(ErrorCode::Buzz, "Settings commands are the operator’s alone."));
    }
    if matches!(cmd, Command::WebKey {}) && *from != Sender::Operator {
        return Some(ErrorBody::new(ErrorCode::Buzz, "The dashboard’s key is the operator’s alone."));
    }
    if let Some(e) = pick_buzz(state, from, cmd) {
        return Some(e);
    }
    if let Some(e) = door_buzz(state, from, cmd) {
        return Some(e);
    }
    // Every message an agent sends carries its kind, a `say` as a reply's (fac-18); the operator's needs none.
    if let (Command::Say { kind: None, .. }, Sender::Agent(_)) = (cmd, from) {
        return Some(ErrorBody::new(
            ErrorCode::Buzz,
            "An agent's message carries its kind, as a reply's does: `--kind request`, `response` or `update`.",
        ));
    }
    if let Command::MessageSendNow { place, seq } = cmd {
        let target = crate::messages::receipts::posted(state, place, *seq)?;
        return stopping(state, from, Some(&target.agent.key), true);
    }
    if let Some(e) = approve_buzz(state, from, cmd) {
        return Some(e);
    }
    if let (Command::ReviewMerge { project, pr, .. }, false) = (cmd, *from == Sender::Operator) {
        return Some(ErrorBody::new(
            ErrorCode::Buzz,
            format!(
                "Reviewing and merging {project}'s PR {pr} is the operator's: nothing merges a colleague's PR on an agent's or an orchestrator's word. A plain `review` reports its findings to him."
            ),
        ));
    }
    if let Some(e) = other_buzz(state, from, cmd, ctx) {
        return Some(e);
    }
    // Both or neither of card and agent is the command's own shape refusal, not a question of authority.
    if let Command::Stop { card, agent } | Command::Resume { card, agent } = cmd
        && card.is_some() != agent.is_some()
    {
        return stopping_as(state, from, agent.as_ref(), false, &cmd.name());
    }
    if let Command::Resolve { card, n, .. } | Command::Answer { card, n, .. } = cmd {
        let declines = matches!(cmd, Command::Resolve { declined: Some(true), dropped: None, .. });
        let drops = matches!(cmd, Command::Resolve { declined: None | Some(false), dropped: Some(_), .. });
        return crate::reviews::findings::buzz(state, from, card, *n, declines, drops);
    }
    if let Command::Reword { card, .. } = cmd {
        return crate::reviews::reword::buzz(state, from, card);
    }
    if let Some(e) = landing_buzz(state, from, cmd, ctx) {
        return Some(e);
    }
    None
}

// Picking a seat's model and effort is the operator's or its owning project's orchestrator's (fac-997).
fn pick_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Pick { agent, account, .. } = cmd else { return None };
    let denied = "Picking a seat’s model and effort is the operator’s or its owning project’s orchestrator’s alone.";
    match from {
        Sender::Operator => None,
        Sender::Orchestrator(project) => {
            let owned = crate::agents::models::resolve_key(agent)
                .and_then(|key| crate::memory::seat_card(state, &key))
                .is_some_and(|c| c.project == *project);
            if !owned {
                return Some(ErrorBody::new(ErrorCode::Buzz, denied));
            }
            account.is_some().then(|| {
                ErrorBody::new(
                    ErrorCode::Buzz,
                    "Choosing a Claude account with `--account` is the operator’s alone; omit `--account` to use the seat’s pool or the sole eligible pool.",
                )
            })
        }
        Sender::Agent(_) | Sender::Pa | Sender::Engine => Some(ErrorBody::new(ErrorCode::Buzz, denied)),
    }
}

// Merging or settling a held action needs the operator's consent (M3.1).
fn landing_buzz(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Option<ErrorBody> {
    if *from == Sender::Operator {
        return None;
    }
    let (card, action) = if let Command::Merge { card } = cmd {
        (card.clone(), false)
    } else if let Command::ActionRetry { action }
    | Command::ActionDrop { action }
    | Command::ActionDone { action, .. } = cmd
    {
        let Some(ActionWhat::Merge { card, .. } | ActionWhat::MoveBase { card, .. }) =
            state.actions.get(action.as_str()).map(|a| &a.what)
        else {
            return Some(ErrorBody::new(ErrorCode::Buzz, "Settling a held action is the operator's alone."));
        };
        (card.clone(), true)
    } else {
        return None;
    };
    if let Some(c) = card_exact_or_lowercase(state, &card)
        && let Some(project) = ctx.config.projects.get(&c.project)
    {
        return merge_buzz(from, c, card.as_str(), project);
    }
    action
        .then(|| ErrorBody::new(ErrorCode::Buzz, format!("Settling {card}'s landing action is the operator's alone.")))
}

fn other_buzz(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Option<ErrorBody> {
    if matches!(cmd, Command::Post { .. }) && !matches!(from, Sender::Operator | Sender::Orchestrator(_)) {
        return Some(ErrorBody::new(ErrorCode::Buzz, "Only the operator or an orchestrator may use `post`."));
    }
    orchestrator_buzz(from, cmd)
        .or_else(|| triage_buzz(state, from, cmd))
        .or_else(|| memory_buzz(state, from, cmd, ctx))
        .or_else(|| stance_buzz(from, cmd))
        .or_else(|| alarm_buzz(state, from, cmd))
        .or_else(|| answer_ack_buzz(state, from, cmd, ctx))
        .or_else(|| spawn_buzz(from, cmd))
        .or_else(|| preview_buzz(state, from, cmd))
        .or_else(|| run_buzz(from, cmd))
        .or_else(|| rereview_buzz(state, from, cmd))
        .or_else(|| rebrief_buzz(state, from, cmd))
        .or_else(|| findings_triage_buzz(state, from, cmd))
        .or_else(|| crate::attachments::buzz(state, from, cmd))
}

// A project's stream is its orchestrator's (fac-119, fac-244): nobody else hooks it; only the operator can manually
// give an ask or send a section to review (fac-230).
fn orchestrator_buzz(from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let words = if let (Command::Hook {}, false) = (cmd, matches!(from, Sender::Orchestrator(_))) {
        "`hook` is a project's orchestrator's stream: it hooks with `mork ctl --as orchestrator:<project> hook`, nobody else.".to_owned()
    } else if let (Command::Wakes {}, false) = (cmd, matches!(from, Sender::Orchestrator(_))) {
        "`wakes` is a project's orchestrator's: use `mork ctl --as orchestrator:<project> wakes`.".to_owned()
    } else if let (Command::Give { ask }, false) = (cmd, *from == Sender::Operator) {
        format!("Giving {ask} to its orchestrator is the operator's: his button hands it an ask, nobody else does.")
    } else if let (Command::Opinion { ask }, false) = (cmd, *from == Sender::Operator) {
        format!(
            "Asking an orchestrator for an opinion on {ask} is the operator's: his button requests advice, nobody else does."
        )
    } else if let (Command::Lookback { project, .. }, false) = (cmd, *from == Sender::Operator) {
        format!("Starting {project}'s look-back is the operator's: no seat or orchestrator starts one.")
    } else if let (Command::OrchestratorReview { .. }, false) = (cmd, *from == Sender::Operator) {
        "Sending a section to review is the operator's: his buttons in main's tabs send it, nobody else does."
            .to_owned()
    } else {
        return None;
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// A Dream seat's project is checked here and each note's kind before the deletion.
fn triage_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::NotesDelete { project, .. } = cmd else { return None };
    if *from == Sender::Operator
        || from.is_orchestrator()
        || crate::memory::dream_foreman(state, from).is_some_and(|c| c.project == *project)
    {
        return None;
    }
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        "Only the operator, an orchestrator or a Dream foreman folding its project's lessons may delete notes."
            .to_owned(),
    ))
}

fn memory_buzz(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Option<ErrorBody> {
    let (Command::MemoryWrite { memory, .. } | Command::MemoryDelete { memory, .. }) = cmd else { return None };
    let owned = |p: &mork_types::ProjectId| {
        if memory == GENERAL { ctx.config.mork.project.as_ref() == Some(p) } else { p.as_str() == memory }
    };
    let words = match from {
        Sender::Operator => return None,
        Sender::Orchestrator(p) if owned(p) => return None,
        Sender::Agent(_)
            if memory != GENERAL
                && crate::memory::dream_foreman(state, from).is_some_and(|c| c.project.as_str() == memory) =>
        {
            return None;
        }
        Sender::Agent(key)
            if state.agents.get(key).is_some_and(|a| a.retiring.as_ref().is_some_and(|r| r.asked && !r.resumed)) =>
        {
            let own = crate::memory::seat_card(state, key);
            if memory != GENERAL && own.is_some_and(|c| c.project.as_str() == memory) {
                return None;
            }
            let scope = match own {
                Some(c) => format!("On your closing turn you may edit only the `{}` project memory.", c.project),
                None => "Your seat has no project memory to edit on its closing turn.".to_owned(),
            };
            format!("{scope} {}", crate::memory::lesson_note_help(ctx.config.mork.project.as_ref()))
        }
        Sender::Agent(_) => format!(
            "Writing or deleting your project's memory requires your closing turn. {}",
            crate::memory::lesson_note_help(ctx.config.mork.project.as_ref())
        ),
        Sender::Engine | Sender::Orchestrator(_) | Sender::Pa if ctx.config.mork.project.is_some() => format!(
            "Writing or deleting the `{memory}` memory isn't yours: an orchestrator writes its own project's memory, only Mork's orchestrator writes `{GENERAL}`, and the operator writes any."
        ),
        Sender::Engine | Sender::Orchestrator(_) | Sender::Pa => format!(
            "Writing or deleting the `{memory}` memory isn't yours: an orchestrator writes its own project's memory, and the operator writes any (`{GENERAL}` is the operator's alone when no Mork project is configured)."
        ),
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// A pool's stance governs its quota availability (fac-794): the operator's or an orchestrator's.
fn stance_buzz(from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    if !matches!(cmd, Command::Stance { .. } | Command::PoolReset { .. })
        || *from == Sender::Operator
        || from.is_orchestrator()
    {
        return None;
    }
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        "A quota pool's stance or early reset is the operator's or an orchestrator's: every seat is refused.",
    ))
}

// Closing a card's alarm is the operator's, or an orchestrator's: its own seat doesn't clear it (fac-157).
fn alarm_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Ack { ask } = cmd else { return None };
    if *from == Sender::Operator || from.is_orchestrator() {
        return None;
    }
    state.asks.get(ask.as_str()).filter(|a| a.kind == mork_types::ask::AskKind::Alarm)?;
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        format!(
            "Closing the alarm {ask} is the operator's, or an orchestrator's: no agent clears a card's alarm, its own seat's neither."
        ),
    ))
}

fn answer_ack_buzz(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Option<ErrorBody> {
    let Command::Ack { ask } = cmd else { return None };
    let a = state.asks.get(ask.as_str()).filter(|a| a.open && a.kind == mork_types::ask::AskKind::Answer)?;
    let card = |id: &CardId| state.cards.get(id).cloned();
    if crate::messages::asks::owns_ask(state, card, ctx.config.mork.project.as_ref(), a, Some(from)) {
        return None;
    }
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        format!("Only the operator or the orchestrator that owns {ask} may close it with `ack`."),
    ))
}

fn spawn_buzz(from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    use mork_types::reply::Role;
    let Command::Spawn { card, .. } = cmd else { return None };
    let id = CardId::new(card.as_str().to_lowercase());
    let owns = |r| matches!(from, Sender::Agent(k) if *k == crate::messages::requests::agent_of(&id, r).key);
    if owns(Role::Builder) || owns(Role::Foreman) {
        return None;
    }
    let words =
        format!("{card}'s own seat, its builder or foreman, spawns its researchers and reviewers where allowed.");
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// A card's preview runs on the operator's call (fac-222); its own builder may only restart it while it is on (fac-348).
fn preview_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let (Command::Preview { card, .. } | Command::Demo { card }) = cmd else { return None };
    let builder = format!("{}/builder", id_exact_or_lowercase(state, card));
    let restart = matches!(cmd, Command::Preview { action: None, .. })
        || matches!(cmd, Command::Preview { action: Some(a), .. } if a == "restart");
    if *from == Sender::Operator || (restart && matches!(from, Sender::Agent(k) if k.as_str() == builder)) {
        return None;
    }
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        format!(
            "{card}'s preview is the operator's: he types /preview or /demo in {card}'s room. Its builder may restart it while it is on (`preview {card} restart`); no seat starts or stops it."
        ),
    ))
}

// An orchestrator sets visual mode only at start; later changes remain the operator's (fac-504).
fn run_buzz(from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let words = if let (Command::Visual { card, .. }, false) = (cmd, *from == Sender::Operator) {
        format!(
            "{card}'s visual mode is the operator's: his switch in {card}'s room turns it on or off; an orchestrator sets it only as it starts a card (`start --visual`). A builder suggests it by raising its hand."
        )
    } else if let (Command::Start { card, visual: Some(true), .. }, Sender::Agent(_)) = (cmd, from) {
        format!(
            "Starting {card} in visual mode is the operator's, or an orchestrator's: start it without `--visual` and suggest it by raising a hand."
        )
    } else {
        return None;
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// Sending a card back to brief is the operator's, its builder's (fac-638) or its project's orchestrator's (fac-877).
fn rebrief_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Brief { card, .. } = cmd else { return None };
    let card = id_exact_or_lowercase(state, card);
    let own = matches!(from, Sender::Agent(a) if a.as_str() == format!("{card}/builder"));
    let project = state.cards.get(&card).map(|c| &c.project);
    let orchestrator = matches!(from, Sender::Orchestrator(p) if Some(p) == project);
    if *from == Sender::Operator || own || orchestrator {
        return None;
    }
    let words = format!(
        "Sending {card} back to brief is the operator's, its own builder's or its project's orchestrator's: a seat suggests it to {card}'s builder, which raises any open question with the project's orchestrator."
    );
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// Triaging a red triage ask is the operator's or the card's project's orchestrator's (fac-680, fac-982).
fn findings_triage_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Triage { card, .. } = cmd else { return None };
    if *from == Sender::Operator {
        return None;
    }
    let id = id_exact_or_lowercase(state, card);
    let routed = state.cards.get(&id).is_some_and(|c| {
        matches!(from, Sender::Orchestrator(p) if p == &c.project)
            && c.triage.as_ref().is_some_and(|t| {
                state.asks.get(&t.ask).is_some_and(|a| {
                    a.open && a.kind == mork_types::ask::AskKind::Triage && crate::messages::delegate::routed(a, c)
                })
            })
    });
    if routed {
        return None;
    }
    let words = format!(
        "Triaging {card}'s failed review findings is the operator's, or its project's orchestrator's while {card}'s red triage ask is open."
    );
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// Reviewing our card's PR again is its builder's own judgement, the operator's or an orchestrator's (fac-349, fac-352).
fn rereview_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Rereview { card, .. } = cmd else { return None };
    let id = id_exact_or_lowercase(state, card);
    let builder = crate::messages::requests::agent_of(&id, mork_types::reply::Role::Builder).key;
    if *from == Sender::Operator || from.is_orchestrator() || from.label() == builder.as_str() {
        return None;
    }
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        format!("Reviewing {id}'s PR again is its builder's, the operator's or an orchestrator's: ask {builder}."),
    ))
}

/// Whether `from` may stop or interrupt `target`'s turn (fac-78, fac-446): the operator anyone; an orchestrator
/// a whole card, or any agent only to interrupt; a card's seat its spawned children; others no one.
pub fn stopping(state: &State, from: &Sender, target: Option<&AgentKey>, interrupt: bool) -> Option<ErrorBody> {
    stopping_as(state, from, target, interrupt, "stop")
}

fn stopping_as(
    state: &State,
    from: &Sender,
    target: Option<&AgentKey>,
    interrupt: bool,
    command: &str,
) -> Option<ErrorBody> {
    let verb = if command == "resume" { "Resuming" } else { "Stopping" };
    if from.is_orchestrator() {
        if interrupt || target.is_none() {
            return None;
        }
        let words = format!(
            "{verb} an agent is the operator's or the seat's that spawned it: an orchestrator stops or resumes whole cards and may interrupt a turn with `say --delivery now`."
        );
        return Some(ErrorBody::new(ErrorCode::Buzz, words));
    }
    let Sender::Agent(me) = from else { return None };
    let words = match (target, target.and_then(|key| state.agents.get(key))) {
        (None, _) => format!(
            "{verb} a whole card is the operator's or an orchestrator's: no seat stops or resumes a card, its own included; a card's seat stops or resumes only its own subagents, with `--agent`."
        ),
        // An unknown key is the command's own refusal to name: no seat is wrong about an agent that isn't there.
        (Some(_), None) => return None,
        (Some(_), Some(agent)) if agent.parent.as_ref() == Some(me) => return None,
        (Some(t), Some(_)) => format!(
            "{verb} {t}'s turn, or interrupting it, is the operator's, or the seat's that spawned it (an orchestrator's too, to interrupt): {me} didn't spawn it."
        ),
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// Answering a door call's ask is the operator's alone, whichever command tries it.
fn door_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    if *from == Sender::Operator {
        return None;
    }
    let is_door = |id: &str| state.actions.get(id).is_some_and(|a| matches!(a.what, ActionWhat::Door(_)));
    let action = if let Command::DoorOnce { ask } | Command::DoorNo { ask } = cmd {
        state.asks.get(ask.as_str()).and_then(|a| a.action.clone()).unwrap_or_default()
    } else if let Command::ActionDrop { action } | Command::ActionDone { action, .. } = cmd
        && is_door(action.as_str())
    {
        action.clone()
    } else {
        return None;
    };
    let what = state
        .actions
        .get(action.as_str())
        .map_or_else(|| "a door call".to_owned(), |a| crate::decide::actions::words(&a.what));
    Some(ErrorBody::new(
        ErrorCode::Buzz,
        format!(
            "Answering {what} is the operator's: the door's asks are his alone. He answers with /door.once or /door.no on its ask."
        ),
    ))
}

// Landing is the merge train's: a card enters it when its gates pass and lands once its candidate
// passes, no agent's word moving it (fac-68, decision 3); `/merge` stays the operator's, as it was.
fn merge_buzz(
    from: &Sender,
    _c: &mork_types::card::Card,
    card: &str,
    project: &mork_types::config::ProjectConfig,
) -> Option<ErrorBody> {
    if *from == Sender::Operator {
        return None;
    }
    let base = &project.base;
    let forge = project.forge.label();
    let words = match project.forge.hosted() {
        false => format!(
            "Merging {card} into {base} is the merge train's: once its gates pass its candidate is verified, its review round and any configured suite, and it lands from the merge queue's front; nothing lands on {base} on an agent's or an orchestrator's word. The operator's /merge in {card}'s room says where it stands."
        ),
        true if !project.forge.merges_on_approval() => {
            format!("The operator merges {card} into {base} by hand on {forge}.")
        }
        true => format!(
            "Only the operator's approval on {forge} merges {card} into {base}: its PR is published once its gates pass and its candidate is verified, and his approval merges it while that verification stands on the approved head; nothing merges on an agent's or an orchestrator's word. The operator's /merge in {card}'s room says where it stands."
        ),
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

// The card's project's orchestrator approves a non-visual card's open outline ask (fac-982).
fn approve_buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Command::Approve { card, .. } = cmd else { return None };
    if *from == Sender::Operator {
        return None;
    }
    let id = id_exact_or_lowercase(state, card);
    let c = state.cards.get(&id);
    let visual = c.is_some_and(|c| c.visual && c.stage == mork_types::card::Stage::Brief);
    if c.is_some_and(|c| crate::lifecycle::brief::given_plan_holder(state, from, c)) {
        return None;
    }
    let words = if visual {
        format!(
            "{card} is a visual card: its outline and plans are approved by the operator alone. Neither an agent nor an orchestrator approves it, and its approve ask is never given. He approves it with /approve or the approve button; words in {card}'s room don't."
        )
    } else {
        format!(
            "The /approve command is the operator's, or its project's orchestrator's while a non-visual {card}'s approve-brief ask is open (no outline or visual plan approves itself). The operator may still approve that outline himself. Use /approve or its button; words in the room never approve."
        )
    };
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}
