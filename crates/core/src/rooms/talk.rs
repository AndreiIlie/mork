// The chat: the operator's sends, each one request, and what the PA takes, answers and reports.

use mork_types::pa_room::{
    Kept, Moved, Noted, Records, RequestMoves, RequestState, Room, RoomEnd, RoomReply, RoomRequest, RoomSend, RoomTake,
    SentDraft, Spoken, Write,
};
use mork_types::protocol::ErrorBody;
use serde_json::{Value, json};

use super::{Asked, Ruled, Ruling, all_covered, check_id, covered, drafts, fits, invalid, refused, repeats, worded};

fn sent(request: &RoomRequest, draft: Option<SentDraft>, repeated: bool) -> Value {
    json!({"room.send": {
        "message": request.id, "seq": request.seq, "state": request.state, "draft": draft, "repeated": repeated,
    }})
}

pub(super) fn send(asked: Asked<'_>, room: &Room, a: &RoomSend, records: &Records) -> Ruled {
    check_id(&a.message, "message")?;
    if let Some(e) = records.entries.get(&a.message) {
        repeats(&e.hash, asked.hash, &a.message)?;
    }
    if let Some((m, draft)) = records.messages.get(&a.message) {
        repeats(&m.hash, asked.hash, &a.message)?;
        let request = request(records, &a.message)?;
        return Ok(Ruling::answer(sent(request, *draft, true)));
    }
    covered(room, a.project.as_ref())?;
    all_covered(room, &a.references)?;
    if let Some(p) = a.point.as_ref().filter(|p| !records.points.contains_key(*p)) {
        return Err(refused(format!("no point `{p}` in this room")));
    }
    if a.quotes.is_empty() && a.references.is_empty() {
        worded(&a.text, "a message")?;
    }
    let data = Spoken {
        from: asked.from.clone(),
        time: asked.now,
        text: a.text.clone(),
        quotes: a.quotes.clone(),
        references: a.references.clone(),
        point: a.point.clone(),
        requests: vec![a.message.clone()],
        entries: Vec::new(),
    };
    fits(&data)?;
    let (draft, cleared) = match a.draft {
        Some(revision) => {
            let (draft, write) = drafts::sent(drafts::slot(a.point.as_ref()), revision, &a.message, records);
            (Some(draft), write)
        }
        None => (None, None),
    };
    let request = RoomRequest {
        id: a.message.clone(),
        seq: records.next.message,
        project: a.project.clone(),
        state: RequestState::Saved,
        moves: RequestMoves::default(),
    };
    let kept = Kept { id: a.message.clone(), seq: request.seq, hash: asked.hash.to_owned(), data };
    let answer = sent(&request, draft, false);
    let mut writes = vec![Write::Message(kept, draft), Write::Request(request)];
    writes.extend(cleared);
    Ok(Ruling { writes, answer })
}

fn request<'r>(records: &'r Records, id: &str) -> Result<&'r RoomRequest, ErrorBody> {
    records.requests.get(id).ok_or_else(|| refused(format!("no request `{id}` in this room")))
}

pub(super) fn take(asked: Asked<'_>, a: &RoomTake, records: &Records) -> Ruled {
    let r = request(records, &a.request)?;
    let id = &a.request;
    match r.state {
        RequestState::Saved => {}
        RequestState::Handed => {
            return Err(refused(format!(
                "`{id}` was already handed over and its outcome is unknown: it is never handed over again. Report it with `room.end` once you know how it ended."
            )));
        }
        RequestState::Completed | RequestState::Interrupted => {
            return Err(refused(format!("`{id}` was already handed over and is {}", r.state.as_str())));
        }
    }
    let Some((m, _)) = records.messages.get(id) else { return Err(refused(format!("no message `{id}` in this room"))) };
    let by = Moved { by: asked.from.clone(), time: asked.now };
    let moves = RequestMoves { handed: Some(by), ended: None };
    let taken = RoomRequest { state: RequestState::Handed, moves, ..r.clone() };
    let (ids, count) = &records.unknown;
    let answer = json!({"room.take": {
        "request": taken, "message": m.data, "unknown": ids, "unknown_more": count.saturating_sub(ids.len() as u64),
    }});
    Ok(Ruling { writes: vec![Write::Request(taken)], answer })
}

fn replied(id: &str, seq: u64, chat: bool, repeated: bool) -> Value {
    let list = if chat { "messages" } else { "entries" };
    json!({"room.reply": {"message": id, "seq": seq, "list": list, "repeated": repeated}})
}

pub(super) fn reply(asked: Asked<'_>, a: &RoomReply, records: &Records) -> Ruled {
    check_id(&a.message, "message")?;
    if let Some((m, _)) = records.messages.get(&a.message) {
        repeats(&m.hash, asked.hash, &a.message)?;
        return Ok(Ruling::answer(replied(&a.message, m.seq, true, true)));
    }
    if let Some(e) = records.entries.get(&a.message) {
        repeats(&e.hash, asked.hash, &a.message)?;
        return Ok(Ruling::answer(replied(&a.message, e.seq, false, true)));
    }
    worded(&a.text, "a reply")?;
    if a.requests.is_empty() && a.entries.is_empty() {
        return Err(invalid("a reply names what it answers: give `requests`, `entries` or both"));
    }
    for id in &a.requests {
        handed(request(records, id)?)?;
    }
    for id in &a.entries {
        if !records.entries.get(id).is_some_and(|e| matches!(e.data, Noted::Event { .. })) {
            return Err(refused(format!("no entry `{id}` in this room")));
        }
    }
    let (from, time, text, id) = (asked.from.clone(), asked.now, a.text.clone(), a.message.clone());
    let hash = asked.hash.to_owned();
    // What it answers places it, never the turn it was written in: a notice's reply stays out of the chat.
    let (write, seq) = if a.requests.is_empty() {
        let data = Noted::Reply { time, from, text, entries: a.entries.clone() };
        fits(&data)?;
        (Write::Entry(Kept { id, seq: records.next.entry, hash, data }), records.next.entry)
    } else {
        let (requests, entries) = (a.requests.clone(), a.entries.clone());
        let data = Spoken { from, time, text, quotes: vec![], references: vec![], point: None, requests, entries };
        fits(&data)?;
        (Write::Message(Kept { id, seq: records.next.message, hash, data }, None), records.next.message)
    };
    Ok(Ruling { writes: vec![write], answer: replied(&a.message, seq, !a.requests.is_empty(), false) })
}

fn handed(r: &RoomRequest) -> Result<(), ErrorBody> {
    if r.state == RequestState::Saved {
        return Err(refused(format!("`{}` was never handed over: take it with `room.take` first", r.id)));
    }
    Ok(())
}

pub(super) fn end(asked: Asked<'_>, a: &RoomEnd, records: &Records) -> Ruled {
    if a.requests.is_empty() {
        return Err(invalid("name the requests that ended"));
    }
    let to = RequestState::from(a.outcome);
    let mut writes = Vec::new();
    for id in &a.requests {
        let r = request(records, id)?;
        handed(r)?;
        if r.state == to {
            continue;
        }
        if r.state != RequestState::Handed {
            return Err(refused(format!("`{id}` is already {}: nothing was changed", r.state.as_str())));
        }
        let ended = Some(Moved { by: asked.from.clone(), time: asked.now });
        let moves = RequestMoves { ended, ..r.moves.clone() };
        writes.push(Write::Request(RoomRequest { state: to, moves, ..r.clone() }));
    }
    Ok(Ruling { writes, answer: json!({"room.end": {"requests": a.requests, "state": to}}) })
}
