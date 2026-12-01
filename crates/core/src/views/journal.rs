use std::collections::BTreeSet;

use mork_types::ProjectId;
use mork_types::state::{Message, Sender};
use serde::Serialize;
use serde_json::{Value, json};

use crate::state::State;

const BUDGET: usize = 600 * 1024;
const TEXT_MAX: usize = 64 * 1024;
const WORDS_MAX: usize = 4 * 1024;

/// Whose journal the sender reaches, with no project limit for Mork's own card seats.
pub fn scope(state: &State, from: &Sender, mork: Option<&ProjectId>) -> Result<Option<ProjectId>, String> {
    super::search::scope(state, from).map(|p| p.filter(|p| Some(p) != mork))
}

/// Whether a target project is within the sender's journal reach.
pub fn reaches(scope: Option<&ProjectId>, target: &ProjectId) -> bool {
    scope.is_none_or(|p| p == target)
}

/// Refuses a place outside the sender's reach: a project-limited seat reads only its project's cards' places.
pub fn reach<'a>(
    state: &State,
    from: &Sender,
    mork: Option<&ProjectId>,
    places: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let places: Vec<&str> = places.into_iter().collect();
    if let Some(place) = places.iter().find(|p| mork_types::arena::of_arena(p)) {
        return Err(format!("`{place}` is an Arena match's place: no read shows a match's seats"));
    }
    let Some(project) = scope(state, from, mork)? else { return Ok(()) };
    let theirs = |place: &str| {
        let owner = crate::messages::places::card_of(state, place)
            .and_then(|c| state.cards.get(&c).map(|c| &c.project).or_else(|| state.unloaded.cards.get(&c)?.as_ref()));
        owner == Some(&project)
    };
    match places.into_iter().find(|p| !theirs(p)) {
        Some(place) => Err(format!("`{place}` is no place of {project}'s cards, all a seat of that project reads")),
        None => Ok(()),
    }
}

/// The journal position an event selector names.
pub enum Anchor {
    Seq(i64),
    At(i64),
    Before(i64),
}

/// A validated, bounded journal request.
pub struct Read {
    pub card: String,
    pub count: u64,
    pub anchor: Anchor,
    pub kinds: Vec<String>,
}

impl Read {
    /// Accepts at most one selector, none meaning the newest rows, and a positive count; card ids follow the
    /// other card reads.
    pub fn new(
        card: &str,
        count: u64,
        seq: Option<u64>,
        at: Option<u64>,
        before: Option<u64>,
        kinds: Vec<String>,
    ) -> Result<Self, String> {
        let (selector, anchor): (Option<u64>, fn(i64) -> Anchor) = match (seq, at, before) {
            (Some(n), None, None) => (Some(n), Anchor::Seq),
            (None, Some(n), None) => (Some(n), Anchor::At),
            (None, None, Some(n)) => (Some(n), Anchor::Before),
            (None, None, None) => (None, Anchor::Before),
            _ => return Err("name at most one of `seq`, `at` or `before`".into()),
        };
        if count == 0 {
            return Err("`count` must be greater than zero".into());
        }
        // With no selector, every stored seq is below it, so the page is the newest rows.
        let n = match selector {
            Some(n) => i64::try_from(n).map_err(|_| "the selector exceeds the journal's integer range")?,
            None => i64::MAX,
        };
        Ok(Self { card: card.to_lowercase(), count, anchor: anchor(n), kinds })
    }

    /// Whether this row's kind was requested, or no kinds were specified.
    pub fn includes(&self, kind: &str) -> bool {
        self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind)
    }
}

fn seat(card: &str, name: &str) -> bool {
    name.strip_prefix(card).and_then(|s| s.strip_prefix('/')).is_some_and(|s| !s.is_empty())
}

/// A cardless row belongs only through a named seat, place or exact job id, never through its text.
pub fn cardless(card: &str, jobs: &BTreeSet<String>, kind: &str, data: &Value) -> bool {
    let owns_job = |job: Option<&Value>| job.and_then(Value::as_str).is_some_and(|id| jobs.contains(id));
    let named = ["agent", "from", "to", "place"].into_iter().any(|field| {
        data.get(field).and_then(Value::as_str).is_some_and(|s| seat(card, s) || field == "place" && s == card)
    });
    named
        || data.pointer("/from/agent").and_then(Value::as_str).is_some_and(|s| seat(card, s))
        || owns_job(data.get("job"))
        || kind == "limits" && owns_job(data["read"].get("job"))
}

/// A stored event, with the message or hand its data points at when one is retained.
#[derive(Serialize)]
pub struct Row {
    pub seq: i64,
    pub time: i64,
    pub kind: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Value>,
}

/// The stored message with history's text limits and an explicit truncation mark.
pub fn message(m: Message) -> Value {
    let mut v = serde_json::to_value(m).unwrap_or_default();
    let mut cut = false;
    for (path, max) in
        [("/text", TEXT_MAX), ("/headline", WORDS_MAX), ("/hand/message", TEXT_MAX), ("/hand/headline", WORDS_MAX)]
    {
        if let Some(Value::String(s)) = v.pointer_mut(path) {
            cut |= trim(s, max);
        }
    }
    if let Some(fs) = v.get_mut("findings").and_then(Value::as_array_mut) {
        for f in fs {
            if let Some(Value::String(s)) = f.get_mut("proof") {
                cut |= trim(s, WORDS_MAX);
            }
        }
    }
    v["cut"] = json!(cut);
    v
}

fn trim(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
    true
}

#[derive(Default)]
struct Side {
    seen: u64,
    bytes: usize,
    full: bool,
    rows: Vec<Row>,
}

/// A page collecting each side nearest first, without retaining a card's whole journal.
pub struct Page {
    card: String,
    pivot: i64,
    limits: [u64; 2],
    sides: [Side; 2],
    oversized: Option<i64>,
}

impl Page {
    /// Splits an event's count before and from its pivot, or keeps a backward page alone.
    pub fn new(read: &Read, pivot: i64) -> Self {
        let before = matches!(read.anchor, Anchor::Before(_));
        let left = if before { read.count } else { read.count / 2 };
        Self {
            card: read.card.clone(),
            pivot,
            limits: [left, if before { 0 } else { read.count - left }],
            sides: Default::default(),
            oversized: None,
        }
    }

    /// Counts a matching row and says whether its payload is still needed for this side.
    pub fn wants(&mut self, side: usize) -> bool {
        let s = &mut self.sides[side];
        s.seen += 1;
        !s.full && s.seen <= self.limits[side]
    }

    /// Retains a nearest row while it fits; an indivisible oversized row is reported at the end.
    pub fn offer(&mut self, side: usize, row: Row) {
        let size = serde_json::to_vec(&row).map_or(BUDGET + 1, |v| v.len());
        let s = &mut self.sides[side];
        if size > BUDGET && s.rows.is_empty() {
            self.oversized = Some(row.seq);
        }
        s.full = s.bytes.saturating_add(size) > BUDGET;
        if !s.full {
            s.bytes += size;
            s.rows.push(row);
        }
    }

    /// Gives the rows oldest first, with exact omitted counts, keeping those nearest the pivot.
    pub fn answer(mut self) -> Result<Value, String> {
        if let Some(seq) = self.oversized {
            return Err(format!("journal row {seq} cannot fit in one history page"));
        }
        let mut size = serde_json::to_vec(&self.value()).map_or(usize::MAX, |v| v.len());
        while size > BUDGET {
            if self.sides.iter().map(|s| s.rows.len()).sum::<usize>() == 1 {
                return Err("the journal row cannot fit in one history answer".into());
            }
            let distances = self.sides.each_ref().map(|s| s.rows.last().map(|r| r.seq.abs_diff(self.pivot)));
            let side = if distances[0] >= distances[1] { 0 } else { 1 };
            let Some(row) = self.sides[side].rows.pop() else {
                return Err("the journal page cannot fit in one history answer".into());
            };
            size = size.saturating_sub(serde_json::to_vec(&row).map_or(0, |v| v.len() + 1));
            if size <= BUDGET {
                size = serde_json::to_vec(&self.value()).map_or(usize::MAX, |v| v.len());
            }
        }
        Ok(self.value())
    }

    fn value(&self) -> Value {
        let [left, right] = &self.sides;
        let rows: Vec<&Row> = left.rows.iter().rev().chain(right.rows.iter()).collect();
        json!({"history.journal": {"card": self.card, "rows": rows,
            "earlier": left.seen - left.rows.len() as u64, "later": right.seen - right.rows.len() as u64}})
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use mork_types::card::Card;
    use mork_types::reply::Role;
    use mork_types::state::{Place, Sender};
    use mork_types::{AgentKey, CardId, PlaceId, ProjectId, SeatName};

    use super::{Anchor, Read, cardless, reach};
    use crate::messages::places::Who;
    use crate::state::State;

    fn seats() -> State {
        let mut state = State::default();
        for (id, project) in [("web-1", "web"), ("web-2", "web"), ("fac-1", "mork"), ("ex-1", "example")] {
            let c = Card { id: CardId::new(id), project: project.into(), ..Card::default() };
            state.cards.insert(c.id.clone(), c);
            let who = Who {
                key: AgentKey::new(format!("{id}/foreman")),
                seat: SeatName::new("foreman"),
                role: Role::Foreman,
                place: PlaceId::new(id),
            };
            let a = crate::post::new_agent(&who);
            state.agents.insert(a.key.clone(), a);
        }
        state.unloaded.cards.insert("lookback-web-1".into(), Some("web".into()));
        state.unloaded.cards.insert("lookback-example-1".into(), Some("example".into()));
        state.unloaded.cards.insert("lookback-web-2".into(), None);
        for id in ["web-2/spec", "web-2/challenge", "ex-1/spec"] {
            state.places.insert(id.into(), Place { id: id.into(), next_number: 1 });
        }
        state
    }

    fn reads(from: &str, places: &[&str]) -> bool {
        let from = Sender::Agent(AgentKey::new(from));
        reach(&seats(), &from, Some(&ProjectId::new("mork")), places.iter().copied()).is_ok()
    }

    #[test]
    fn a_seat_reads_only_its_own_projects_places() {
        let own = [
            "web-1",
            "web-2",
            "web-2/spec",
            "web-2/challenge",
            "web-2/foreman/dm",
            "web-2/researcher-1/dm",
            "web-2/builder-1/dm",
            "lookback-web-1",
            "lookback-web-1/foreman/dm",
        ];
        assert!(reads("web-1/foreman", &own));
        for out in [
            "ex-1",
            "ex-1/spec",
            "ex-1/foreman/dm",
            "lookback-example-1",
            "lookback-web-2",
            "fac-1",
            "main",
            "screen",
            "nowhere",
            "web-1/spec",
            "web-1/challenge",
        ] {
            assert!(!reads("web-1/foreman", &[out]), "{out}");
            assert!(!reads("web-1/foreman", &["web-1", out]), "{out} beside a place of its own");
        }
    }

    #[test]
    fn morks_own_seats_and_non_seats_read_every_place() {
        let all = ["web-1", "ex-1/foreman/dm", "main", "screen", "nowhere"];
        assert!(reads("fac-1/foreman", &all));
        let state = seats();
        assert!(reach(&state, &Sender::Operator, Some(&ProjectId::new("mork")), all).is_ok());
    }

    #[test]
    fn a_seat_of_no_card_is_refused() {
        assert!(!reads("gone-1/foreman", &["web-1"]));
    }

    #[test]
    fn limits_rows_belong_to_the_card_that_owns_the_read_job() {
        let jobs = BTreeSet::from(["job-1".to_owned()]);
        let belongs = |read| cardless("fac-1", &jobs, "limits", &json!({"changed": [], "read": read}));
        assert!(belongs(json!({"job": "job-1", "at": 24})));
        assert!(!belongs(json!({"job": "job-10", "at": 24})));
        assert!(!belongs(json!(null)));
    }

    #[test]
    fn no_selector_reads_the_newest_rows() {
        let read = Read::new("FAC-1", 5, None, None, None, Vec::new());
        assert!(matches!(read.map(|r| r.anchor), Ok(Anchor::Before(i64::MAX))));
    }

    #[test]
    fn two_selectors_are_refused() {
        let read = Read::new("fac-1", 5, Some(1), None, Some(2), Vec::new());
        assert_eq!(read.err().as_deref(), Some("name at most one of `seq`, `at` or `before`"));
    }
}
