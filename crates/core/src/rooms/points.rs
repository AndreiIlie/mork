// Talking points, and the operator's decisions, which alone settle them. Neither makes a request.

use mork_types::pa_room::{Decided, Kept, Raised, Records, Room, RoomDecide, RoomPoint, Write};
use mork_types::state::Sender;
use serde_json::{Value, json};

use super::{Asked, Ruled, Ruling, check_id, covered, fits, refused, repeats, worded};

fn opened(id: &str, seq: u64, repeated: bool) -> Value {
    json!({"room.point": {"point": id, "seq": seq, "repeated": repeated}})
}

pub(super) fn open(asked: Asked<'_>, room: &Room, a: &RoomPoint, records: &Records) -> Ruled {
    check_id(&a.point, "point")?;
    if let Some(p) = records.points.get(&a.point) {
        repeats(&p.kept.hash, asked.hash, &a.point)?;
        return Ok(Ruling::answer(opened(&a.point, p.kept.seq, true)));
    }
    covered(room, a.project.as_ref())?;
    worded(&a.text, "a point")?;
    let data = Raised {
        by: asked.from.clone(),
        time: asked.now,
        text: a.text.clone(),
        project: a.project.clone(),
        source: a.source.clone(),
    };
    fits(&data)?;
    let seq = records.next.point;
    let kept = Kept { id: a.point.clone(), seq, hash: asked.hash.to_owned(), data };
    Ok(Ruling { writes: vec![Write::Point(kept)], answer: opened(&a.point, seq, false) })
}

fn recorded(id: &str, seq: u64, point: Option<&String>, repeated: bool) -> Value {
    json!({"room.decide": {"decision": id, "seq": seq, "settled": point, "repeated": repeated}})
}

pub(super) fn decide(asked: Asked<'_>, room: &Room, a: &RoomDecide, records: &Records) -> Ruled {
    check_id(&a.decision, "decision")?;
    if let Some(d) = records.decisions.get(&a.decision) {
        repeats(&d.hash, asked.hash, &a.decision)?;
        return Ok(Ruling::answer(recorded(&a.decision, d.seq, d.data.point.as_ref(), true)));
    }
    covered(room, a.project.as_ref())?;
    worded(&a.text, "a decision")?;
    if let Some(m) = &a.message
        && !records.messages.get(m).is_some_and(|(k, _)| k.data.from == Sender::Operator)
    {
        return Err(refused(format!("`{m}` is no message of the operator's in this room")));
    }
    if let Some(p) = &a.point {
        open_point(p, a, records)?;
    }
    let data = Decided {
        time: asked.now,
        text: a.text.clone(),
        point: a.point.clone(),
        message: a.message.clone(),
        project: a.project.clone(),
        source: a.source.clone(),
    };
    fits(&data)?;
    let seq = records.next.decision;
    let kept = Kept { id: a.decision.clone(), seq, hash: asked.hash.to_owned(), data };
    let mut writes = vec![Write::Decision(kept)];
    writes.extend(a.point.clone().map(|p| Write::Settled(p, a.decision.clone())));
    Ok(Ruling { writes, answer: recorded(&a.decision, seq, a.point.as_ref(), false) })
}

fn open_point(point: &str, a: &RoomDecide, records: &Records) -> Result<(), mork_types::protocol::ErrorBody> {
    let Some(p) = records.points.get(point) else {
        return Err(refused(format!("no point `{point}` in this room")));
    };
    if let Some(by) = &p.decision {
        return Err(refused(format!("point `{point}` was settled by decision `{by}`")));
    }
    if a.message.is_none() {
        return Err(refused("settling a point names the operator's message that settled it: give `message`"));
    }
    Ok(())
}
