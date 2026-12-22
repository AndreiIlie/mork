use mork_types::CardId;
use mork_types::Command;
use mork_types::choice::Difficulty;
use mork_types::reply::Role;
use mork_types::state::Sender;
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::State;

use super::{child, spawnable, task};

/// Rates and seats a child before posting its task.
pub(crate) fn spawn(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let Command::Spawn { card, role, task: task_text, difficulty, topic } = cmd else {
        return Decision::refused("not a spawn command");
    };
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(c) = state.cards.get(&id) else { return Decision::refused(format!("no card `{id}`")) };
    if let Err(e) = spawnable(c, *role) {
        return Decision::refused(e);
    }
    if let Some(e) = crate::reviews::retire::fenced(state, from, &id, *role) {
        return Decision::refused(e);
    }
    if task_text.trim().is_empty() {
        return Decision::invalid("`task` is empty: a child starts on its task");
    }
    let topic = match spawn_topic(*role, topic.as_deref()) {
        Ok(topic) => topic,
        Err(e) => return Decision::refused(e),
    };
    let (who, mut agent) = child(state, c, *role);
    let Sender::Agent(parent) = from else { return Decision::refused("a child needs a seat to report to") };
    agent.parent = Some(parent.clone());
    agent.topic.clone_from(&topic);
    match Difficulty::for_seat(agent.seat.as_str(), difficulty) {
        Ok(rating) => agent.difficulty = Some(rating),
        Err(e) => return Decision::refused(e),
    }
    let mut p = Poster::for_ctx(state, ctx);
    if let Err(e) = crate::agents::choice::assign_in(&mut p, &mut agent, crate::agents::choice::Why::Start, None, ctx)
        && !e.wait_for_five_hour
    {
        return Decision::refused(e.message);
    }
    p.put_agent(agent);
    task(&mut p, &who, from, task_text.trim());
    p.touch_place(who.place.as_str());
    let event = spawn_event(&who.key, *role, topic);
    p.journal("child.spawned", Some(id.as_str()), event);
    let mut d = Decision::ok(json!({"spawn": {"agent": who.key.as_str(), "place": who.place.as_str()}}));
    p.finish(&mut d);
    d
}

fn spawn_event(key: &mork_types::AgentKey, role: Role, topic: Option<String>) -> Value {
    let mut event = json!({"agent": key.as_str(), "role": role.as_str()});
    if let Some(topic) = topic {
        event["topic"] = json!(topic);
    }
    event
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
