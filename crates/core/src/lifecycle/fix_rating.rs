//! A full card's builder is rated again at each fix or join request on its last deliverable (fac-879): at its last
//! failed review round's fix rating until its next submission, else at its deliverables' highest rating per topic.

use mork_types::card::{Card, Mode};
use mork_types::choice::Difficulty;
use mork_types::reply::Role;
use mork_types::{AgentKey, CardId};

use crate::decide::Ctx;
use crate::messages::requests::agent_of;
use crate::post::Poster;

/// Rates the card's builder for the fix or join request just sent to it; a rating it already has changes nothing.
/// Requests during an earlier deliverable leave its own rating: only the last one's fixes cover the whole change.
pub(crate) fn for_request(p: &mut Poster<'_>, id: &CardId) {
    let follows = super::submission::another_follows;
    let Some(card) = p.card(id).filter(|c| c.mode == Mode::Full && !follows(c)) else { return };
    let Some(rating) = card.fix_difficulty.or(card.peak_difficulty) else { return };
    let unchanged = p.agent(&agent_of(id, Role::Builder).key).is_some_and(|a| a.difficulty.as_ref() == Some(&rating));
    if !unchanged {
        let ctx = p.ctx;
        rate_builder(p, id, rating, ctx);
    }
}

/// Rates the card's builder and chooses its pair again, keeping an operator's pick; its DM takes the same rating and
/// pair.
pub(crate) fn rate_builder(p: &mut Poster<'_>, id: &CardId, rating: Difficulty, ctx: Ctx<'_>) {
    let key = agent_of(id, Role::Builder).key;
    let Some(mut a) = p.agent(&key) else { return };
    let _ = crate::reviews::picks::rate(p, &mut a, rating, ctx);
    if let Some(mut dm) = p.agent(&AgentKey::new(format!("{key}/dm"))) {
        dm.difficulty.clone_from(&a.difficulty);
        if let Some(pair) = crate::agents::foremen::rooms_pair(p, &a) {
            crate::agents::models::apply_pick(&mut dm, pair);
        }
        p.put_agent(dm);
    }
    p.put_agent(a);
}

/// A triage that declines every finding of its round ends that round's fix rating: a suite-only fix takes the peak.
pub(crate) fn round_declined(p: &mut Poster<'_>, c: &mut Card) {
    c.fix_difficulty = None;
    p.put_card(c.clone());
}

/// The card's peak rating raised by a deliverable's: the higher of each topic either names. A card with no peak
/// recorded keeps none, since its earlier deliverables' ratings are unknown.
pub(crate) fn raise_peak(card: &mut Card, rating: &Difficulty) {
    if let Some(peak) = card.peak_difficulty.as_mut() {
        *peak = highest(peak, rating);
    }
}

/// The outline's approve starts the peak at its first deliverable's rating; one a replaced outline left is raised.
pub(crate) fn start_peak(card: &mut Card, rating: &Difficulty) {
    let peak = card.peak_difficulty.as_ref().map_or_else(|| rating.clone(), |peak| highest(peak, rating));
    card.peak_difficulty = Some(peak);
}

fn highest(a: &Difficulty, b: &Difficulty) -> Difficulty {
    match (a, b) {
        (Difficulty::Topics(x), Difficulty::Topics(y)) => {
            let mut out = x.clone();
            for (topic, rating) in y {
                let kept = out.entry(*topic).or_insert(*rating);
                *kept = (*kept).max(*rating);
            }
            Difficulty::Topics(out)
        }
        (Difficulty::Bare(x), Difficulty::Bare(y)) => Difficulty::Bare((*x).max(*y)),
        // A builder is always rated per topic, so a mixed pair can't arise; the later rating stands.
        (Difficulty::Bare(_), Difficulty::Topics(_)) | (Difficulty::Topics(_), Difficulty::Bare(_)) => b.clone(),
    }
}
