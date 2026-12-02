use super::{Event, Histories, History, cost_group, group, percent};
use crate::views::burn::{parent_of, run_start};
use mork_types::quality::{BuilderRow, FirstPass, QualityGroup, QualitySpend, SpendRow};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Run<'a> {
    pub(crate) rows: &'a [Event],
    pub(crate) mode: &'a str,
    pub(crate) parent: Option<(&'a str, i64)>,
    pub(crate) start: i64,
}

pub(crate) fn runs(history: &History) -> Vec<Run<'_>> {
    let mut starts = Vec::new();
    let mut current = 1;
    for (i, e) in history.rows.iter().enumerate() {
        if let Some(n) = run_start(&e.kind, &e.data, current) {
            if starts.is_empty() || n != current {
                starts.push(i);
            }
            current = n;
        }
    }
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts.push(history.rows.len());
    let mut mode = history.mode.as_str();
    starts
        .windows(2)
        .filter_map(|pair| {
            let rows = &history.rows[pair[0]..pair[1]];
            let start = rows.first()?.seq;
            if let Some(m) = rows.iter().find(|e| e.kind == "card.start").and_then(|e| e.text("mode")) {
                mode = m
            }
            let parent = rows.iter().find_map(|e| parent_of(&e.kind, &e.data).map(|id| (id, e.seq)));
            Some(Run { rows, mode, parent, start })
        })
        .collect()
}

pub(crate) fn builder_spawn(e: &Event) -> bool {
    e.kind == "child.spawned" && e.text("role") == Some("builder") && e.text("deliverable").is_some()
}

pub(crate) fn ran(row: &Event) -> bool {
    row.data["ran"].as_bool().unwrap_or_else(|| {
        row.data["delta"].as_u64().unwrap_or(0) > 0
            || row.data["tokens"].as_object().is_some_and(|t| t.values().any(|v| v.as_u64().unwrap_or(0) > 0))
    })
}

pub(crate) struct BuilderSeat<'a> {
    pub(crate) build: Option<&'a Event>,
    pub(crate) turn: Option<&'a Event>,
}

impl<'a> BuilderSeat<'a> {
    pub(crate) fn credited(&self) -> Option<&'a Event> {
        self.build.or(self.turn)
    }
}

pub(crate) fn builder_seats(rows: &[Event]) -> BTreeMap<&str, BuilderSeat<'_>> {
    let mut seats = BTreeMap::new();
    for e in rows {
        let Some(agent) = e.text("agent") else { continue };
        if builder_spawn(e) {
            seats.insert(agent, BuilderSeat { build: None, turn: None });
        } else if e.kind == "cost"
            && ran(e)
            && let Some(seat) = seats.get_mut(agent)
        {
            seat.turn.get_or_insert(e);
            if e.data["checkout_writer"] == true {
                seat.build.get_or_insert(e);
            }
        }
    }
    seats
}

pub(crate) fn builder<'a>(rows: &'a [Event], asked: Option<&Event>) -> Option<&'a Event> {
    let asked = asked?;
    submitted(rows, asked.text("submitted"), asked.seq)
}

pub(crate) fn submitted<'a>(rows: &'a [Event], head: Option<&str>, before: i64) -> Option<&'a Event> {
    let mut pending = None;
    let mut submissions = BTreeMap::new();
    let mut built = Vec::new();
    let mut cost = None;
    for e in rows.iter().take_while(|e| e.seq < before) {
        match e.kind.as_str() {
            "cost" if e.text("agent").is_some_and(|a| a.ends_with("/foreman") || a.ends_with("/builder")) => {
                cost = Some(e)
            }
            "reply" if e.text("outcome") == Some("built") && e.text("agent") == cost.and_then(|r| r.text("agent")) => {
                built.push(cost)
            }
            "build.requested" => pending = cost.filter(|r| r.text("job") == e.text("job")),
            "build.submitted" => {
                if let Some(head) = e.text("head") {
                    submissions.insert(head, pending);
                }
            }
            _ => {}
        }
    }
    if let Some(head) = head {
        return submissions.get(head).copied().flatten();
    }
    if let [only] = built.as_slice() { *only } else { None }
}

fn rounds_before(reviews: &[&Event], seq: i64) -> usize {
    reviews.iter().filter(|e| e.kind == "review.verdict" && e.seq < seq).count()
}

pub(crate) fn verified<'a>(run: &Run<'a>, reviews: &[&Event]) -> Option<(&'a Event, bool)> {
    let event = run.rows.iter().find(|e| e.kind == "merge.tested")?;
    Some((event, rounds_before(reviews, event.seq) == 1))
}

fn builder_groups(project: &str, rows: &[Event], observed: Option<&Event>) -> BTreeSet<QualityGroup> {
    let before = observed.map_or(i64::MAX, |e| e.seq);
    builder_seats(&rows[..rows.partition_point(|e| e.seq < before)])
        .into_values()
        .filter_map(|seat| seat.credited())
        .map(|e| group(project, "builder", Some(e)))
        .collect()
}

#[derive(Default)]
struct Totals {
    builders: BTreeMap<QualityGroup, (FirstPass, Vec<usize>)>,
    spend: BTreeMap<QualityGroup, (u128, usize, bool)>,
}

impl Totals {
    fn count(&mut self, since: i64, card: &History, run: &Run<'_>, reviews: &[&Event]) {
        let verified = verified(run, reviews).filter(|(e, _)| e.time >= since);
        let landed = run.rows.iter().find(|e| e.kind == "card.landed").filter(|e| e.time >= since);
        if verified.is_none() && landed.is_none() {
            return;
        }
        let first = reviews.iter().copied().find(|e| e.kind == "review.asked");
        let mut groups = builder_groups(&card.project, run.rows, verified.map(|(e, _)| e).or(landed));
        if groups.is_empty() && !run.rows.iter().any(builder_spawn) {
            groups.insert(group(&card.project, "builder", builder(run.rows, first)));
        }
        for key in groups {
            let (row, samples) = self.builders.entry(key).or_default();
            if let Some((_, first_pass)) = verified {
                row.verified += 1;
                row.first_pass += usize::from(first_pass);
            }
            if let Some(n) = landed.map(|e| rounds_before(reviews, e.seq)).filter(|n| *n > 0) {
                row.landed += 1;
                samples.push(n);
            }
        }
        if landed.is_some() {
            self.spend(card, run, reviews);
        }
    }

    fn spend(&mut self, card: &History, run: &Run<'_>, reviews: &[&Event]) {
        let costs = run.rows.iter().map(|e| (e, false)).chain(reviews.iter().map(|&e| (e, true)));
        let mut worked = BTreeSet::new();
        for (e, review) in costs.filter(|(e, _)| e.kind == "cost") {
            let key = cost_group(card, e, review);
            let first = worked.insert(key.clone());
            let (total, cards, unknown) = self.spend.entry(key).or_default();
            *total += u128::from(e.data["delta"].as_u64().unwrap_or_default());
            *cards += usize::from(first);
            *unknown |= e.data["unknown"].as_bool().unwrap_or(false);
        }
    }

    fn finish(self) -> (Vec<BuilderRow>, Vec<SpendRow>) {
        let builders = self
            .builders
            .into_iter()
            .map(|(group, (mut counts, mut rounds))| {
                rounds.sort_unstable();
                let n = rounds.len();
                counts.median_rounds = (n > 0).then(|| (rounds[(n - 1) / 2] as f64 + rounds[n / 2] as f64) / 2.0);
                counts.first_pass_percent = percent(counts.first_pass, counts.verified);
                BuilderRow { group, counts }
            })
            .collect();
        let spend = self
            .spend
            .into_iter()
            .map(|(group, (total, cards, unknown))| SpendRow {
                group,
                spend: QualitySpend { cards, unknown, average_dollars: total as f64 / cards as f64 / 1_000_000.0 },
            })
            .collect();
        (builders, spend)
    }
}

pub(crate) fn with_runs(cards: &Histories, mut visit: impl FnMut(&str, &Run<'_>, &[&Event])) {
    let runs: BTreeMap<_, _> = cards.iter().map(|(id, history)| (id.as_str(), runs(history))).collect();
    let mut linked = BTreeMap::<_, Vec<&Event>>::new();
    for review in runs.values().flatten() {
        let Some((parent, at)) = review.parent else { continue };
        let Some(owner) = runs.get(parent).and_then(|all| all.iter().rev().find(|r| r.start <= at)) else { continue };
        // A review's closing turns can settle after its parent starts another run.
        linked.entry((parent, owner.start)).or_default().extend(review.rows.iter().filter(|e| e.seq >= owner.start));
    }
    for (id, runs) in runs {
        for run in runs.iter().filter(|r| r.mode == "full") {
            let mut children = linked.remove(&(id, run.start)).unwrap_or_default();
            children.sort_by_key(|e| e.seq);
            visit(id, run, &children);
        }
    }
}

pub(super) fn aggregate(since: i64, cards: &Histories) -> (Vec<BuilderRow>, Vec<SpendRow>) {
    let mut totals = Totals::default();
    with_runs(cards, |id, run, children| totals.count(since, &cards[id], run, children));
    totals.finish()
}
