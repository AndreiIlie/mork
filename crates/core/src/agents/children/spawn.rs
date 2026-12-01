use mork_types::CardId;
use mork_types::Command;
use mork_types::choice::Difficulty;
use mork_types::reply::Role;
use mork_types::state::Sender;
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::State;
use mork_types::card::Card;
use mork_types::state::MessageKind;

use super::{builders, child, one_seat, spawnable, task};

/// Rates and seats a child before posting its task.
pub(crate) fn spawn(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Spawn { card, role, task: task_text, difficulty, topic, deliverable } = cmd else {
        return Decision::refused("not a spawn command");
    };
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(c) = state.cards.get(&id) else { return Decision::refused(format!("no card `{id}`")) };
    if let Err(e) = spawnable(c, *role).and_then(|()| one_seat(state, c, *role)) {
        return Decision::refused(e);
    }
    if *role != Role::Builder && task_text.trim().is_empty() {
        return Decision::invalid("`task` is empty: a child starts on its task");
    }
    let topic = match spawn_topic(*role, topic.as_deref()) {
        Ok(topic) => topic,
        Err(e) => return Decision::refused(e),
    };
    let deliverable = match builder_deliverable(state, c, *role, deliverable.as_deref()) {
        Ok(name) => name,
        Err(why) => return Decision::refused(why),
    };
    let (who, mut agent) = child(state, c, *role);
    let Sender::Agent(parent) = from else { return Decision::refused("a child needs a seat to report to") };
    agent.parent = Some(parent.clone());
    agent.topic.clone_from(&topic);
    agent.deliverable.clone_from(&deliverable);
    match Difficulty::for_seat(agent.seat.as_str(), difficulty) {
        Ok(rating) => agent.difficulty = Some(rating),
        Err(e) => return Decision::refused(e),
    }
    let mut p = Poster::for_ctx(state, ctx);
    if let Err(e) = crate::agents::choice::assign(&mut p, &mut agent, crate::agents::choice::Why::Start, None, ctx) {
        return Decision::refused(e);
    }
    p.put_agent(agent);
    if *role != Role::Builder {
        task(&mut p, &who, from, task_text.trim());
    } else if !task_text.trim().is_empty() {
        p.post(who.place.as_str(), from.clone(), None, MessageKind::Update, "", task_text.trim());
    }
    if *role == Role::Builder {
        let mut card = c.clone();
        crate::agents::required::challenge_builder(&mut p, &mut card, &who, ctx.config);
        p.put_card(card);
    }
    p.touch_place(who.place.as_str());
    let event = spawn_event(&who.key, *role, topic, deliverable);
    p.journal("child.spawned", Some(id.as_str()), event);
    let mut d = Decision::ok(json!({"spawn": {"agent": who.key.as_str(), "place": who.place.as_str()}}));
    p.finish(&mut d);
    d
}

fn spawn_event(key: &mork_types::AgentKey, role: Role, topic: Option<String>, deliverable: Option<String>) -> Value {
    let mut event = json!({"agent": key.as_str(), "role": role.as_str()});
    if let Some(topic) = topic {
        event["topic"] = json!(topic);
    }
    if let Some(deliverable) = deliverable {
        event["deliverable"] = json!(deliverable);
    }
    event
}

fn builder_deliverable(state: &State, card: &Card, role: Role, name: Option<&str>) -> Result<Option<String>, String> {
    if role != Role::Builder {
        return if name.is_none() { Ok(None) } else { Err("only a builder takes --deliverable".into()) };
    }
    let name = name.ok_or("a builder needs --deliverable")?;
    if card.draft.is_none() || !card.plan.as_ref().and_then(|p| p.deliverable()).is_some_and(|d| d.name == name) {
        return Err(format!("{} has no current saved plan for `{name}`", card.id));
    }
    if builders(state, card).any(|a| a.deliverable.as_deref() == Some(name)) {
        return Err(format!("the deliverable `{name}` already has a builder"));
    }
    Ok(Some(name.to_owned()))
}

fn spawn_topic(role: Role, topic: Option<&str>) -> Result<Option<String>, &'static str> {
    // The room list needs the topic on one line beside the reviewer's name.
    let topic = topic.map(mork_types::chat::line);
    match (role, topic.as_deref()) {
        (Role::Reviewer, None | Some("")) => {
            Err("a reviewer needs its topic: `spawn --topic '<topic>'`, in your own words")
        }
        (Role::Reviewer, Some(_)) | (_, None) => Ok(topic),
        (_, Some(_)) => Err("only a reviewer has a topic: drop `--topic`"),
    }
}
