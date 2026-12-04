//! `reword` (fac-918): a PR review card's finding whose comment the outward check refused gets new words and its
//! comment asked again; a PR verdict whose findings the check would refuse goes back to its foreman once.

use mork_types::action::{ActionStatus, ActionWhat, RewordReply};
use mork_types::card::{Card, Mode, Stage};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::reply::{Outcome, Reply};
use mork_types::state::Sender;
use mork_types::{ActionId, CardId};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::Who;
use crate::post::Poster;
use crate::state::State;

/// The new words `reword` gives a finding: its summary, its proof, or both.
pub struct Words<'a> {
    pub summary: Option<&'a str>,
    pub proof: Option<&'a str>,
}

/// `reword <card> <n>`: replaces an unresolved finding's summary or proof, its comment refused and never
/// posted, and asks its comment again with them.
pub(super) fn reword(state: &State, from: &Sender, card: &CardId, n: u64, words: &Words<'_>, ctx: Ctx<'_>) -> Decision {
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(mut c) = state.cards.get(&id).cloned().filter(|c| c.mode == Mode::Review && c.pr.is_some()) else {
        return Decision::refused(format!("`reword` rewords a PR review card's finding; {id} isn't one"));
    };
    let (summary, proof) = (words.summary.map(str::trim), words.proof.map(str::trim));
    if let Err(why) = eligible(state, &c, n, summary, proof) {
        return Decision::refused(why);
    }
    let Some(r) = c.review.as_deref_mut() else { return Decision::refused("the card has no review") };
    let Some(x) = r.raised.iter_mut().find(|x| u64::from(x.n) == n) else {
        return Decision::refused("no such finding");
    };
    let (old, line, file, found) = (x.summary.clone(), x.line, x.file.clone(), x.n);
    if let Some(s) = summary {
        x.summary = s.to_owned();
    }
    if let Some(s) = proof {
        x.proof = s.to_owned();
    }
    let (new_summary, new_proof) = (x.summary.clone(), x.proof.clone());
    let dropped = x.action.clone();
    r.reword.remove(&found);
    for f in c.findings.iter_mut().filter(|f| f.file == file && f.line == line && f.summary == old) {
        f.summary.clone_from(&new_summary);
        f.proof.clone_from(&new_proof);
    }
    let mut p = Poster::for_ctx(state, ctx);
    let Some(ActionWhat::Comment { source, card, pr, file, line, repo, .. }) =
        dropped.and_then(|a| p.action(a.as_str())).map(|a| a.what)
    else {
        return Decision::refused(format!("finding #{n}'s refused comment is no longer available"));
    };
    let body = super::findings::parts_body(&new_summary, &new_proof);
    p.put_card(c);
    let what = ActionWhat::Comment { source, card, pr, file, line, body, repo };
    let Some(action) = super::findings::comment(&mut p, what, true) else {
        return Decision::refused("the comment has no card");
    };
    asked(&mut p, &id, found, &action);
    p.journal("review.reworded", Some(id.as_str()), json!({"n": n, "from": from.label(), "action": action}));
    let mut d = Decision::ok(json!({"reword": {"card": id, "n": n, "action": action}}));
    p.finish(&mut d);
    d
}

fn eligible(state: &State, c: &Card, n: u64, summary: Option<&str>, proof: Option<&str>) -> Result<(), String> {
    if summary.is_none() && proof.is_none() {
        return Err("give the finding's new `--summary`, `--proof` or both".into());
    }
    if summary.is_some_and(str::is_empty) {
        return Err("a finding's summary can't be empty".into());
    }
    if c.stage != Stage::Review {
        return Err(format!("{} isn't in review: its findings are no longer posted", c.id));
    }
    let x = c
        .review
        .as_ref()
        .and_then(|r| r.raised.iter().find(|x| u64::from(x.n) == n))
        .ok_or_else(|| format!("{} has no finding #{n}", c.id))?;
    if x.resolved {
        return Err(format!("finding #{n} is already resolved"));
    }
    if x.comment.is_some() {
        return Err(format!("finding #{n}'s comment is already posted: reply on its thread instead"));
    }
    let refused = x.action.as_ref().and_then(|a| state.actions.get(a.as_str()));
    if !refused.is_some_and(|a| a.status == ActionStatus::Dropped && matches!(a.what, ActionWhat::Comment { .. })) {
        return Err(format!("finding #{n}'s comment wasn't refused: only a refused comment is reworded"));
    }
    Ok(())
}

fn asked(p: &mut Poster<'_>, id: &CardId, n: u32, action: &ActionId) {
    let Some(mut c) = p.card(id) else { return };
    if let Some(x) = c.review.as_deref_mut().and_then(|r| r.raised.iter_mut().find(|x| x.n == n)) {
        x.action = Some(action.clone());
    }
    p.put_card(c);
}

/// Who may reword a review card's finding: its own foreman, the operator or an orchestrator.
pub fn buzz(from: &Sender, card: &CardId) -> Option<ErrorBody> {
    let id = card.as_str().to_lowercase();
    let foreman = matches!(from, Sender::Agent(key) if key.as_str() == format!("{id}/foreman"));
    if foreman || *from == Sender::Operator || from.is_orchestrator() {
        return None;
    }
    let words = format!("Rewording {id}'s findings is its foreman's, the operator's or an orchestrator's.");
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

/// A refused finding comment waits for its rewording, its foreman asked with the finding's number and the
/// command; another comment keeps the plain request. The review card ends only once it is reworded or resolved.
pub(crate) fn comment_refused(p: &mut Poster<'_>, card: &CardId, action: &ActionId, words: &str) {
    let seat = crate::messages::requests::primary(p, card);
    let n = p.card(card).and_then(|c| {
        let r = c.review?;
        r.raised.iter().find(|x| !x.resolved && x.action.as_ref() == Some(action)).map(|x| x.n)
    });
    let Some(n) = n else {
        let text = format!("A comment was refused: {words}. Reword the finding, then post it again.");
        crate::messages::requests::ask_agent(p, card, seat, "Reword a comment", &text);
        return;
    };
    let text = format!(
        "Finding #{n}'s comment was refused: {words}. Reword it with `mork ctl reword {card} {n} --summary '<summary>' --proof '<proof>'` (either or both); the review card waits for it."
    );
    let request = crate::messages::requests::ask_agent(p, card, seat, "Reword a comment", &text);
    if let Some(mut c) = p.card(card)
        && let Some(r) = c.review.as_deref_mut()
    {
        r.reword.insert(n, RewordReply { action: action.clone(), request });
        p.put_card(c);
    }
}

/// What sends a PR review card's failing verdict back once: each finding whose comment the hide list would
/// refuse, by its position. Secrets and Mork's home paths are outside core, caught when the comment posts.
pub(crate) fn verdict_hits(p: &Poster<'_>, who: &Who, r: &Reply, ctx: Ctx<'_>) -> Option<String> {
    if r.outcome != Outcome::ReviewFail || r.findings.is_empty() {
        return None;
    }
    let card = crate::messages::places::card_of(p.state, who.place.as_str()).and_then(|id| p.card(&id))?;
    let pr = card.pr.filter(|_| super::verdict::gives_verdict(who, &card))?;
    if crate::queue::approval::owner(p.state, card.project.as_str(), pr).is_some() {
        return None;
    }
    let lines: Vec<String> = r
        .findings
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let summary = super::verdict::bare_summary(&f.summary);
            let body = super::findings::parts_body(summary, &f.proof);
            let hits = crate::internals::all(&ctx.config.internals, "", &body);
            (!hits.is_empty()).then(|| {
                format!(
                    "Finding {} ({}) would be refused as a PR comment: {}.",
                    i + 1,
                    super::findings::at(&f.file, f.line),
                    hits.join(", ")
                )
            })
        })
        .collect();
    let them = if lines.len() == 1 { "it" } else { "them" };
    (!lines.is_empty())
        .then(|| format!("{} Reword {them}, or repeat the verdict to keep it as it is.", lines.join(" ")))
}
