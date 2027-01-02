// The operator's drafts, each counting its own revisions, and his reading position.

use mork_types::pa_room::{DraftRow, Records, RoomDraft, RoomReading, SentDraft, Unsent, WHOLE, Write};
use serde_json::json;

use super::{Ruled, Ruling, fits, invalid, refused};

// A point's draft is kept under the point's id, the main one under none.
pub(super) fn slot(point: Option<&String>) -> String {
    point.cloned().unwrap_or_default()
}

pub(super) fn save(a: &RoomDraft, records: &Records) -> Ruled {
    if let Some(p) = a.point.as_ref().filter(|p| !records.points.contains_key(*p)) {
        return Err(refused(format!("no point `{p}` in this room")));
    }
    if a.selection.is_some_and(|s| s.start > s.end) {
        return Err(invalid("a selection's `start` is at most its `end`: `direction` says which way it runs"));
    }
    let data = Unsent {
        text: a.text.clone(),
        selection: a.selection,
        quotes: a.quotes.clone(),
        references: a.references.clone(),
    };
    fits(&data)?;
    let slot = slot(a.point.as_ref());
    let current = records.drafts.get(&slot);
    let at = current.map_or(0, |d| d.revision);
    let answer = |revision: u64| json!({"room.draft": {"point": a.point, "revision": revision}});
    if a.base == at {
        let row = DraftRow { revision: at + 1, data, cleared_by: None };
        return Ok(Ruling { writes: vec![Write::Draft(slot, row)], answer: answer(at + 1) });
    }
    // A save whose answer was lost comes again over its old base. A cleared draft is never matched: its words were sent.
    if current.is_some_and(|d| a.base < at && d.cleared_by.is_none() && d.data == data) {
        return Ok(Ruling::answer(answer(at)));
    }
    Err(refused(format!("this draft is at revision {at}, not {}: nothing was saved", a.base)))
}

// The draft a send used, emptied only at the revision it names: newer words stay. One never saved is raised from 0 too,
// so its first save, arriving after the send, is refused.
pub(super) fn sent(slot: String, revision: u64, message: &str, records: &Records) -> (SentDraft, Option<Write>) {
    let at = records.drafts.get(&slot).map_or(0, |d| d.revision);
    if at != revision {
        return (SentDraft { revision: at, cleared: false }, None);
    }
    let row = DraftRow { revision: at + 1, data: Unsent::default(), cleared_by: Some(message.to_owned()) };
    (SentDraft { revision: at + 1, cleared: true }, Some(Write::Draft(slot, row)))
}

pub(super) fn reading(a: &RoomReading, records: &Records) -> Ruled {
    if a.offset > WHOLE {
        return Err(invalid(format!("`offset` is in thousandths of the message's height, at most {WHOLE}")));
    }
    if !records.messages.contains_key(&a.message) {
        return Err(refused(format!("no message `{}` in this room", a.message)));
    }
    let following = a.following.unwrap_or(false);
    let answer = json!({"room.reading": {"message": a.message, "offset": a.offset, "following": following}});
    Ok(Ruling { writes: vec![Write::Reading(a.clone())], answer })
}
