//! A place's conversation (5.7.5): its messages, the page of earlier ones, and the turns between them. Turn positions
//! come from existing jobs and messages, without adding a record (fac-138).

use std::collections::BTreeMap;
use std::path::Path;

use mork_types::card::Mode;
use mork_types::chat::{ChatTurn, MessagesView};
use mork_types::job::JobKind;
use mork_types::reply::Role;
use mork_types::seen::{ReadPoint, TurnView};
use mork_types::state::{Message, Sender};
use mork_types::view::{Author, HistoryPage, ImageView, Line, MessageView};
use mork_types::{AgentKey, PlaceId};

use crate::messages::receipts::{self, Recipient};
use crate::state::State;

/// The largest message page a conversation view publishes.
pub const MESSAGES_MAX: usize = 5000;

/// A place's conversation alone, as `place` shows it (fac-280): nothing of its card, agents or work.
pub fn messages(state: &State, place: &str, tail: Option<u64>, pasted: Option<&Path>) -> MessagesView {
    let seats = receipts::recipients(state, place);
    let (messages, earlier, pinned) = conversation(state, place, tail, &seats, pasted);
    MessagesView { place: PlaceId::new(place), revision: state.revision, messages, earlier, pinned }
}

/// Up to `count` of a place's messages just before the one numbered `before`, oldest first: a
/// page of what a view's tail left out (fac-42).
pub fn history(state: &State, place: &str, before: u64, count: u64, pasted: Option<&Path>) -> HistoryPage {
    let all: Vec<&Message> = state.messages_in(place).collect();
    let open = ask_links(state);
    let rf = review_foreman(state, place);
    let seats = receipts::recipients(state, place);
    let end = all.iter().position(|m| m.seq >= before).unwrap_or(all.len());
    let start = end.saturating_sub(usize::try_from(count).unwrap_or(usize::MAX));
    let messages = all[start..end].iter().map(|m| shown(m, &open, rf.as_ref(), &seats, pasted)).collect();
    HistoryPage { place: PlaceId::new(place), messages, earlier: start, turns: Vec::new() }
}

/// A compact `history` page (fac-897): each message without what only draws the window (`kind`, `pending`, a false
/// `cut`, a null `number` or `hand`, empty `findings`), nor its hand's copies of its headline and text.
pub fn compact(page: &mut serde_json::Value) {
    use serde_json::Value;
    let messages = page.get_mut("messages").and_then(Value::as_array_mut).into_iter().flatten();
    for m in messages.filter_map(Value::as_object_mut) {
        m.remove("kind");
        m.remove("pending");
        m.retain(|k, v| match (k.as_str(), &*v) {
            ("cut", Value::Bool(false)) | ("number" | "hand", Value::Null) => false,
            ("findings", Value::Array(found)) => !found.is_empty(),
            _ => true,
        });
        let Some(mut hand) = m.remove("hand") else { continue };
        if let Some(h) = hand.as_object_mut() {
            if h.get("headline") == m.get("headline") {
                h.remove("headline");
            }
            if h.get("message") == m.get("text") {
                h.remove("message");
            }
        }
        m.insert("hand".into(), hand);
    }
}

// Its latest `tail` messages, never more than any line can carry; how many came before; and
// those of them whose ask is open, which the tail never hides (fac-42).
pub(super) fn conversation(
    state: &State,
    place: &str,
    tail: Option<u64>,
    seats: &[Recipient],
    pasted: Option<&Path>,
) -> (Vec<MessageView>, usize, Vec<MessageView>) {
    let all: Vec<&Message> = state.messages_in(place).collect();
    let open = ask_links(state);
    let tail = tail.map_or(MESSAGES_MAX, |t| usize::try_from(t).unwrap_or(usize::MAX).min(MESSAGES_MAX));
    let earlier = all.len().saturating_sub(tail);
    let rf = review_foreman(state, place);
    let pinned = all[..earlier]
        .iter()
        .filter(|m| open.contains_key(&m.seq))
        .map(|m| shown(m, &open, rf.as_ref(), seats, pasted))
        .collect();
    (all[earlier..].iter().map(|m| shown(m, &open, rf.as_ref(), seats, pasted)).collect(), earlier, pinned)
}

// A review card's foreman reads `review foreman` in its lines, as on the rail (fac-691).
fn review_foreman(state: &State, place: &str) -> Option<AgentKey> {
    let card = crate::messages::places::card_of(state, place)?;
    (state.cards.get(&card)?.mode == Mode::Review).then(|| AgentKey::new(format!("{card}/foreman")))
}

fn shown(
    m: &Message,
    open: &BTreeMap<u64, &mork_types::AskId>,
    review_foreman: Option<&AgentKey>,
    seats: &[Recipient],
    pasted: Option<&Path>,
) -> MessageView {
    let mut v = MessageView { open_ask: open.get(&m.seq).copied().cloned(), ..message(m, pasted) };
    v.pending = receipts::pending(seats, m);
    if let (Sender::Agent(k), Author::Agent { label, .. }) = (&m.from, &mut v.from)
        && Some(k) == review_foreman
    {
        "review foreman".clone_into(label);
    }
    v
}

fn ask_links(state: &State) -> BTreeMap<u64, &mork_types::AskId> {
    state.asks.values().filter(|a| a.open).filter_map(|a| Some((a.seq?, &a.id))).collect()
}

// An engine message to an agent is a marker whose text unfolds under it (fac-384); one to the operator shows whole (5.7.5).
fn message(m: &Message, pasted: Option<&Path>) -> MessageView {
    let (from, kind) = match &m.from {
        Sender::Operator => (Author::Operator, Line::Operator),
        Sender::Orchestrator(p) => (Author::Orchestrator { project: p.to_string() }, Line::Agent),
        Sender::Pa => (Author::Pa, Line::Agent),
        Sender::Engine if m.to.as_deref().is_some_and(|t| t != "operator") => (Author::Engine, Line::Marker),
        Sender::Engine if crate::maintenance::material::is_announcement(m) => (Author::Engine, Line::Marker),
        Sender::Engine => (Author::Engine, Line::Engine),
        Sender::Agent(key) => {
            // The role the message was posted with (M5.26; version 4 filled it in, M5.29); one
            // fac-119 removed reads as none, and draws plain.
            let role = m.role.unwrap_or(Role::Echo);
            let label = key.as_str().split('/').skip(1).collect::<Vec<_>>().join("/");
            (Author::Agent { label, role }, Line::Agent)
        }
    };
    MessageView {
        pending: None,
        seq: m.seq,
        time_ms: m.time,
        from,
        to: m.to.clone(),
        kind,
        intent: m.intent,
        headline: m.headline.clone(),
        text: m.text.clone(),
        cut: false,
        number: m.number,
        hand: m.hand.clone(),
        findings: m.findings.clone(),
        images: m.images.iter().map(|p| image(p, pasted)).collect(),
        open_ask: None,
        choice: m.choice,
    }
}

// Bridge URLs name files relative to the two image stores. Other operator-supplied paths stay local.
fn image(path: &str, pasted: Option<&Path>) -> ImageView {
    let parts: Vec<&str> = path.rsplit('/').take(4).collect();
    let url = match parts.as_slice() {
        [file, "published", job, "jobs"] if !file.is_empty() && !job.is_empty() => {
            Some(format!("/images/{}/{}", encoded(job), encoded(file)))
        }
        _ => pasted.and_then(|pasted| paste_url(path, pasted)),
    };
    ImageView { path: path.to_owned(), url }
}

fn paste_url(path: &str, pasted: &Path) -> Option<String> {
    let (parent, file) = path.rsplit_once('/')?;
    let plain = !matches!(file, "" | "." | "..") && !file.contains(['\\', '\0']);
    (plain && Path::new(parent) == pasted).then(|| format!("/images/pasted/{}", encoded(file)))
}

fn encoded(segment: &str) -> String {
    let keep = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
    segment.bytes().map(|b| if keep(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The jobs belonging between this page's messages, including a turn before its first reply.
pub fn turns(state: &State, place: &str, messages: &[MessageView], before: Option<u64>) -> Vec<ChatTurn> {
    let all: Vec<_> = state.messages_in(place).collect();
    let first = messages.first().map_or(0, |m| m.seq);
    let floor = all.iter().take_while(|m| m.seq < first).last().map_or(0, |m| m.seq);
    // The earliest time from the floor on: a turn made before it and ended before the page can't
    // follow the floor, so it isn't matched against every message (fac-336).
    let since = all.iter().filter(|m| floor > 0 && m.seq >= floor).map(|m| m.time).min().unwrap_or(i64::MIN);
    let mut jobs: Vec<_> = state
        .jobs
        .values()
        .filter(|j| j.kind == JobKind::Turn && place_of(state, &j.owner).as_deref() == Some(place))
        .collect();
    jobs.sort_by_key(|j| (j.spec.created_ms, &j.id));
    jobs.into_iter()
        .filter_map(|j| {
            let overlaps = j.settled_ms.is_none_or(|end| messages.first().is_none_or(|m| end >= m.time_ms));
            if j.spec.created_ms < since && !overlaps {
                return None;
            }
            let after_seq = all
                .iter()
                .filter(|m| m.time < j.spec.created_ms || (m.time == j.spec.created_ms && m.seq < j.seen.unwrap_or(0)))
                .map(|m| m.seq)
                .max()
                .unwrap_or(0);
            ((after_seq >= floor || overlaps) && before.is_none_or(|b| after_seq < b)).then(|| ChatTurn {
                agent: j.owner.clone(),
                after_seq,
                running: j.settled.is_none(),
                step_count: 0,
                turn: TurnView {
                    job: j.id.clone(),
                    read: j.read.iter().flatten().map(|&seq| ReadPoint { seq, step: 0 }).collect(),
                    ..TurnView::default()
                },
            })
        })
        .collect()
}

fn place_of(state: &State, key: &mork_types::AgentKey) -> Option<String> {
    if let Some(a) = state.agents.get(key) {
        return Some(a.place.to_string());
    }
    // A numbered child's key keeps its turns in its DM once the seat is gone.
    let (parent, name) = key.as_str().rsplit_once('/')?;
    if name == "dm" {
        Some(key.to_string())
    } else if name == "planner" {
        Some(crate::messages::places::spec_room(&mork_types::CardId::new(parent)))
    } else if crate::agents::children::child_name(name) {
        Some(format!("{key}/dm"))
    } else {
        Some(parent.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_compact_page_drops_window_fields_and_hand_copies_and_keeps_texts_whole() {
        let mut page = json!({"place": "ex-1", "earlier": 0, "messages": [
            {"seq": 1, "time_ms": 5, "from": {"is": "engine"}, "to": "builder", "kind": "marker", "pending": true,
             "headline": "Build it", "text": "Build it whole", "cut": false, "number": null, "hand": null,
             "findings": []},
            {"seq": 2, "time_ms": 6, "from": {"is": "operator"}, "to": null, "kind": "operator", "headline": "Asks",
             "text": "Which one?", "cut": true, "number": 3,
             "hand": {"headline": "Asks", "message": "Which one?", "ask": true, "options": ["a", "b"]},
             "findings": [{"file": "a.rs"}]},
        ]});
        super::compact(&mut page);
        assert_eq!(
            page["messages"][0],
            json!({"seq": 1, "time_ms": 5, "from": {"is": "engine"}, "to": "builder", "headline": "Build it",
                   "text": "Build it whole"})
        );
        assert_eq!(
            page["messages"][1],
            json!({"seq": 2, "time_ms": 6, "from": {"is": "operator"}, "to": null, "headline": "Asks",
                   "text": "Which one?", "cut": true, "number": 3, "hand": {"ask": true, "options": ["a", "b"]},
                   "findings": [{"file": "a.rs"}]})
        );
        assert_eq!((page["place"].clone(), page["earlier"].clone()), (json!("ex-1"), json!(0)));
    }
}
