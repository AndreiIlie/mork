// Rolling 7-day burn reads for `usage`: queries the journal only when `usage` is requested.

use std::collections::{BTreeMap, BTreeSet};

use mork_core::state::State;
use mork_core::views::burn::{self, Row, WEEK_MS};
use mork_types::CardId;
use mork_types::usage::RecentBurn;

use crate::store::{JournalRow, Store};

fn as_rows(rows: &[JournalRow]) -> Vec<Row<'_>> {
    rows.iter().map(|(t, c, k, d)| (*t, c.as_deref(), k.as_str(), d)).collect()
}

pub(super) fn recent(
    state: &State,
    store: &Store,
    (now, tz_offset_min): (i64, i32),
    claude: super::usage::Claude<'_>,
) -> RecentBurn {
    let since = now.saturating_sub(WEEK_MS);
    let pools = super::usage::quota_pools(state, now, claude);
    // Monthly pools (such as Vibe) reach back further than the rolling 7-day burn window.
    let earliest_pool =
        pools.iter().filter(|p| !p.signed_out && !p.stale).filter_map(|p| p.reset_ms?.checked_sub(p.length_ms?)).min();
    // The daily series and monthly pool windows can reach back further than the week (fac-696).
    let start = burn::series_start(now, tz_offset_min).min(since).min(earliest_pool.unwrap_or(since));
    let all_costs = store.events_since("cost", start).unwrap_or_default();
    let landed = store.events_since("card.landed", start).unwrap_or_default();
    let stages = store.events_since("card.stage", since).unwrap_or_default();
    let daily = burn::daily(now, tz_offset_min, &as_rows(&all_costs), &as_rows(&landed));
    let costs: Vec<JournalRow> = all_costs.iter().filter(|(t, ..)| *t >= since).cloned().collect();
    let cost_refs = as_rows(&costs);
    let pool_cost_refs = as_rows(&all_costs);
    let stage_refs = as_rows(&stages);
    let ended = burn::ended_runs(&stage_refs);

    let mut all_cards: BTreeSet<String> = all_costs.iter().filter_map(|(_, c, _, _)| c.clone()).collect();
    let ended_cards: BTreeSet<String> = ended.iter().map(|(c, _, _)| c.clone()).collect();
    all_cards.extend(ended_cards.iter().cloned());

    let parents = resolve_parents(state, store, &all_cards);
    let owned_rows: BTreeMap<String, Vec<JournalRow>> = ended_cards
        .into_iter()
        .map(|card| {
            let rows = store.card_burn_events(&card).unwrap_or_default();
            (card, rows)
        })
        .collect();
    let card_rows: BTreeMap<String, Vec<Row<'_>>> =
        owned_rows.iter().map(|(card, rows)| (card.clone(), as_rows(rows))).collect();
    let summary =
        burn::recent_with_pool_costs(since, &cost_refs, &pool_cost_refs, &stage_refs, &card_rows, &parents, &pools);
    RecentBurn { daily, ..summary }
}

fn resolve_parents(state: &State, store: &Store, cards: &BTreeSet<String>) -> BTreeMap<String, String> {
    let mut parents = BTreeMap::new();
    let mut missing = Vec::new();
    for id in cards {
        match state.cards.get(&CardId::new(id.as_str())) {
            Some(c) => {
                if let Some(of) = mork_core::reviews::gate::subject_of(c) {
                    parents.insert(id.clone(), of.as_str().to_owned());
                }
            }
            None => missing.push(id.clone()),
        }
    }
    if let Ok(stored) = store.review_parents(&missing) {
        parents.extend(stored);
    }
    parents
}
