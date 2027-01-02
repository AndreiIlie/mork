// One list of a room, a page at a time, each page well inside the longest line of the socket.

use mork_types::pa_room::{DraftRow, RoomList, RoomShow};
use rusqlite::{Row, params};
use serde_json::{Value, json};

use super::{Result, Store, json as column, number, request, to_sql};

const BUDGET: usize = 600 << 10;
const COUNT: u64 = 100;

struct List {
    columns: &'static str,
    from: &'static str,
    row: fn(&Row<'_>) -> Result<Value>,
}

// Each list's table is `t`: a page is cut by its `room` and `seq`, the first column.
fn list(of: RoomList) -> List {
    let (columns, from, row): (_, _, fn(&Row<'_>) -> Result<Value>) = match of {
        RoomList::Messages => (
            "t.seq, t.id, t.data, q.state, q.project",
            "room_messages t LEFT JOIN room_requests q ON q.room = t.room AND q.id = t.id WHERE t.room = ?1",
            message,
        ),
        RoomList::Requests => (
            "t.seq, t.id, t.project, t.state, t.data",
            "room_requests t WHERE t.room = ?1 AND t.state IN ('saved', 'handed')",
            unfinished,
        ),
        RoomList::Points => ("t.seq, t.id, t.data, t.decision", "room_points t WHERE t.room = ?1", point),
        RoomList::Decisions => ("t.seq, t.id, t.data", "room_decisions t WHERE t.room = ?1", plain),
        RoomList::Entries => ("t.seq, t.id, t.data", "room_entries t WHERE t.room = ?1", plain),
        RoomList::Drafts => {
            ("t.seq, t.slot, t.data, t.revision, t.cleared_by", "room_drafts t WHERE t.room = ?1", draft)
        }
    };
    List { columns, from, row }
}

fn plain(r: &Row<'_>) -> Result<Value> {
    let mut v: Value = column(r, 2)?;
    v["id"] = json!(r.get::<_, String>(1)?);
    Ok(v)
}

fn message(r: &Row<'_>) -> Result<Value> {
    let mut v = plain(r)?;
    if let Some(state) = r.get::<_, Option<String>>(3)? {
        v["state"] = json!(state);
        v["project"] = json!(r.get::<_, Option<String>>(4)?);
    }
    Ok(v)
}

fn unfinished(r: &Row<'_>) -> Result<Value> {
    Ok(serde_json::to_value(request(r)?)?)
}

fn point(r: &Row<'_>) -> Result<Value> {
    let mut v = plain(r)?;
    v["decision"] = json!(r.get::<_, Option<String>>(3)?);
    Ok(v)
}

fn draft(r: &Row<'_>) -> Result<Value> {
    let d = DraftRow { revision: number(r, 3)?, data: column(r, 2)?, cleared_by: r.get(4)? };
    let point = Some(r.get::<_, String>(1)?).filter(|slot| !slot.is_empty());
    let mut v = serde_json::to_value(d.data)?;
    v["point"] = json!(point);
    v["revision"] = json!(d.revision);
    v["cleared_by"] = json!(d.cleared_by);
    Ok(v)
}

// The rows before a page's pivot come first, those from it on second.
#[derive(Clone, Copy)]
enum Side {
    Before,
    From,
}

impl Side {
    fn cut(self) -> (&'static str, &'static str) {
        match self {
            Self::Before => ("t.seq < ?2", "DESC"),
            Self::From => ("t.seq >= ?2", "ASC"),
        }
    }
}

// Where a page lies: `pivot`, and how many rows on each side of it.
struct Cut {
    pivot: i64,
    before: u64,
    from: u64,
}

fn cut(a: &RoomShow) -> std::result::Result<Cut, String> {
    let count = a.count.unwrap_or(COUNT);
    if count == 0 {
        return Err("`count` is at least 1".into());
    }
    match (a.before, a.after, a.at) {
        (None, None, None) => Ok(Cut { pivot: i64::MAX, before: count, from: 0 }),
        (Some(n), None, None) => Ok(Cut { pivot: to_sql(n), before: count, from: 0 }),
        (None, Some(n), None) => Ok(Cut { pivot: to_sql(n.saturating_add(1)), before: 0, from: count }),
        (None, None, Some(n)) => Ok(Cut { pivot: to_sql(n), before: count / 2, from: count - count / 2 }),
        _ => Err("give at most one of `before`, `after` and `at`".into()),
    }
}

impl Store {
    /// A page of the list, oldest first, and how many rows lie before and after it.
    pub(crate) fn room_page(&self, a: &RoomShow) -> Result<std::result::Result<Value, String>> {
        let cut = match cut(a) {
            Ok(c) => c,
            Err(why) => return Ok(Err(why)),
        };
        let of = a.list.unwrap_or_default();
        let tx = self.conn.unchecked_transaction()?;
        let (mut rows, mut left) = (Vec::new(), BUDGET);
        if cut.from > 0 {
            // Half the page's bytes at most, so an `at` shows what came before it too.
            let mut half = if cut.before > 0 { BUDGET / 2 } else { BUDGET };
            left -= half;
            rows = self.room_side(a, of, &cut, Side::From, &mut half)?;
            left += half;
        }
        if cut.before > 0 {
            let mut before = self.room_side(a, of, &cut, Side::Before, &mut left)?;
            before.reverse();
            before.append(&mut rows);
            rows = before;
        }
        let first = rows.first().map_or(cut.pivot, |(seq, _)| *seq);
        let next = rows.last().map_or(cut.pivot, |(seq, _)| seq + 1);
        let earlier = self.room_count(a, of, Side::Before, first)?;
        let later = self.room_count(a, of, Side::From, next)?;
        tx.commit()?;
        let rows: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();
        Ok(Ok(json!({"list": of, "rows": rows, "earlier": earlier, "later": later})))
    }

    // The side's rows nearest the pivot, while they fit in `left`. One row always does: a record is far smaller.
    fn room_side(
        &self,
        a: &RoomShow,
        of: RoomList,
        cut: &Cut,
        side: Side,
        left: &mut usize,
    ) -> Result<Vec<(i64, Value)>> {
        let List { columns, from, row } = list(of);
        let (within, order) = side.cut();
        let limit = match side {
            Side::Before => cut.before,
            Side::From => cut.from,
        };
        let sql = format!("SELECT {columns} FROM {from} AND {within} ORDER BY t.seq {order} LIMIT ?3");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut read = stmt.query(params![a.room, cut.pivot, to_sql(limit)])?;
        let mut rows = Vec::new();
        while let Some(r) = read.next()? {
            let seq: i64 = r.get(0)?;
            let mut v = row(r)?;
            v["seq"] = json!(seq);
            let size = v.to_string().len() + 1;
            if size > *left {
                break;
            }
            *left -= size;
            rows.push((seq, v));
        }
        Ok(rows)
    }

    fn room_count(&self, a: &RoomShow, of: RoomList, side: Side, pivot: i64) -> Result<u64> {
        // A message has one request at most, so the join changes no count and would read every message of the room.
        let from = match of {
            RoomList::Messages => "room_messages t WHERE t.room = ?1",
            _ => list(of).from,
        };
        let sql = format!("SELECT count(*) FROM {from} AND {}", side.cut().0);
        let n: i64 = self.conn.prepare_cached(&sql)?.query_row(params![a.room, pivot], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}
