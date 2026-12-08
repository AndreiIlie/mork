//! A card's whiteboards (fac-964): `board.write` and `board.delete` change the board of the row the card is in, and
//! every reader asks here which board a row shows. They post nothing, wake nobody and journal nothing.

use mork_types::card::{Card, Mode};
use mork_types::command::TextList;
use mork_types::state::Sender;
use mork_types::whiteboard::{Node, Whiteboard};
use mork_types::{CardId, Command};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places;
use crate::post::Poster;
use crate::state::{Change, State};

// A card cut into several holds a board for each; with one deliverable or none, the card's own is the only one.
fn cut(c: &Card) -> bool {
    c.plan.as_ref().is_some_and(|p| p.deliverables.len() > 1)
}

/// The board a deliverable's row shows, by its index: its own on a card cut into several, else the card's.
pub(crate) fn board_of(c: &Card, i: usize) -> &Whiteboard {
    match c.plan.as_ref().and_then(|p| p.deliverables.get(i)) {
        Some(d) if cut(c) => &d.whiteboard,
        _ => &c.whiteboard,
    }
}

// Where a write lands: the current deliverable's own board from the outline's approve on, with its index, else the
// card's.
fn target(c: &mut Card) -> (Option<usize>, &mut Whiteboard) {
    let own = c.mode == Mode::Full && cut(c) && super::facts::outline_approved(c);
    let current = c.plan.as_mut().filter(|_| own).and_then(|p| Some((p.current, p.deliverables.get_mut(p.current)?)));
    match current {
        Some((i, d)) => (Some(i), &mut d.whiteboard),
        None => (None, &mut c.whiteboard),
    }
}

// `--links` as `deliverables` takes its names: a list, a JSON array in a string, or one name per line.
fn links(input: Option<&TextList>) -> Vec<String> {
    match input {
        None => Vec::new(),
        Some(TextList::Items(items)) => items.clone(),
        Some(TextList::Text(text)) => serde_json::from_str::<Vec<String>>(text.trim())
            .unwrap_or_else(|_| text.lines().map(str::to_owned).collect()),
    }
}

/// `board.write` and `board.delete`; any other command is refused.
pub(super) fn command(state: &State, from: &Sender, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    let (card, layer, node) = if let Command::BoardWrite { card, layer, node, .. } = cmd {
        (card, layer, Some(node.as_str()))
    } else if let Command::BoardDelete { card, layer, node } = cmd {
        (card, layer, node.as_deref())
    } else {
        return Decision::refused(format!("`{}` isn't a board's command", cmd.name()));
    };
    let mut c = match writable(state, from, card) {
        Ok(c) => c,
        Err(e) => return Decision::refused(e),
    };
    let (at, board) = target(&mut c);
    let edit = if let Command::BoardWrite { text, links: to, url, .. } = cmd {
        let name = node.unwrap_or_default().to_owned();
        let text = text.clone().unwrap_or_default();
        board.write(layer, Node { name, text, links: links(to.as_ref()), url: url.clone() })
    } else {
        board.delete(layer, node)
    };
    if let Err(e) = edit {
        return Decision::refused(e);
    }
    let on = at.map_or(json!("card"), |i| json!(i + 1));
    let mut answer = json!({"card": c.id.as_str(), "board": on, "layer": layer.trim()});
    if let Some(node) = node {
        answer["node"] = json!(node.trim());
    }
    // A deliverable's plan is its board: a write withdraws its waiting recap, so an approve covers the board as it
    // stands. Any other write changes the card alone.
    let waits = c.mode == Mode::Full && super::facts::outline_approved(&c) && (c.draft.is_some() || c.recap);
    if !waits {
        let mut d = Decision::ok(json!({ cmd.name(): answer }));
        d.changes.push(Change::PutCard(Box::new(c)));
        return d;
    }
    let mut p = Poster::for_ctx(state, ctx);
    if super::brief::redraft(&mut p, &mut c) {
        answer["withdrawn"] = json!(true);
    }
    p.put_card(c);
    let mut d = Decision::ok(json!({ cmd.name(): answer }));
    p.finish(&mut d);
    d
}

// A live card, for the operator, an orchestrator or its own room seat: no other agent draws on it.
fn writable(state: &State, from: &Sender, card: &CardId) -> Result<Card, String> {
    let id = CardId::new(card.as_str().to_lowercase());
    let c = match state.cards.get(&id) {
        Some(c) if c.stage.is_live() => c.clone(),
        Some(c) => return Err(format!("{id} is {}: its board no longer changes", c.stage.as_str())),
        None => return Err(format!("no card `{id}`")),
    };
    let seat = places::card_agent(state, &c.id, places::primary_role(c.mode))?;
    if let Sender::Agent(key) = from
        && *key != seat.key
    {
        return Err(format!("the card's own `{}` draws its board", seat.role.as_str()));
    }
    Ok(c)
}
