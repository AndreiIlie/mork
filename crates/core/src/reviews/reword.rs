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
use crate::lifecycle::card_exact_or_lowercase;
use crate::messages::places::Who;
use crate::post::Poster;
use crate::state::State;

/// The new words `reword` gives a finding: its summary, its proof, or both.
pub struct Words<'a> {
    pub summary: Option<&'a str>,
    pub proof: Option<&'a str>,
}

/// A finding's effective text after applying a replacement.
pub struct FindingText<'a> {
    pub summary: &'a str,
    pub proof: &'a str,
}

impl FindingText<'_> {
    /// The exact body queued for the inline comment.
    pub fn body(&self) -> String {
        super::findings::parts_body(self.summary, self.proof)
    }
}

/// `reword <card> <n>`: replaces an unresolved finding's summary or proof, its comment refused and never
/// posted, and asks its comment again with them.
pub(super) fn reword(state: &State, from: &Sender, card: &CardId, n: u64, words: &Words<'_>, ctx: Ctx<'_>) -> Decision {
    let (c, text) = match replacement(state, card, n, words) {
        Ok(replacement) => replacement,
        Err(why) => return Decision::refused(why),
    };
    let mut c = c.clone();
    let id = c.id.clone();
    let Some(r) = c.review.as_deref_mut() else { return Decision::refused("the card has no review") };
    let Some(x) = r.raised.iter_mut().find(|x| u64::from(x.n) == n) else {
        return Decision::refused("no such finding");
    };
    let found = x.n;
    let mut p = Poster::for_ctx(state, ctx);
    let Some(ActionWhat::Comment { source, card, pr, file, line, repo, .. }) =
        x.action.as_ref().and_then(|a| p.action(a.as_str())).map(|a| a.what)
    else {
        return Decision::refused(format!("finding #{n}'s refused comment is no longer available"));
    };
    for f in c.findings.iter_mut().filter(|f| super::findings::same(x, f)) {
        text.summary.clone_into(&mut f.summary);
        text.proof.clone_into(&mut f.proof);
    }
    text.summary.clone_into(&mut x.summary);
    text.proof.clone_into(&mut x.proof);
    r.reword.remove(&found);
    p.put_card(c);
    let what = ActionWhat::Comment { source, card, pr, file, line, body: text.body(), repo };
    let Some(action) = super::findings::ask(&mut p, &id, found, what) else {
        return Decision::refused(format!("finding #{n}'s comment could not be queued"));
    };
    p.journal("review.reworded", Some(id.as_str()), json!({"n": n, "from": from.label(), "action": action}));
    let mut d = Decision::ok(json!({"reword": {"card": id, "n": n, "action": action}}));
    p.finish(&mut d);
    d
}

/// Validates a reword request and returns its review card and effective finding text for the outward check.
pub fn replacement<'a>(
    state: &'a State,
    card: &CardId,
    n: u64,
    words: &Words<'a>,
) -> Result<(&'a Card, FindingText<'a>), String> {
    let Some(c) = card_exact_or_lowercase(state, card).filter(|c| c.mode == Mode::Review && c.pr.is_some()) else {
        return Err(format!("`reword` rewords a PR review card's finding; {card} isn't one"));
    };
    let (summary, proof) = (words.summary.map(str::trim), words.proof.map(str::trim));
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
    Ok((c, FindingText { summary: summary.unwrap_or(&x.summary), proof: proof.unwrap_or(&x.proof) }))
}

/// Who may reword a review card's finding: its own foreman, the operator or an orchestrator.
pub fn buzz(state: &State, from: &Sender, card: &CardId) -> Option<ErrorBody> {
    let id = card_exact_or_lowercase(state, card).map_or_else(|| card.to_lowercase(), |c| c.id.to_string());
    let foreman = matches!(from, Sender::Agent(key) if key.as_str() == format!("{id}/foreman"));
    if foreman || *from == Sender::Operator || from.is_orchestrator() {
        return None;
    }
    let words = format!("Rewording {id}'s findings is its foreman's, the operator's or an orchestrator's.");
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

/// Requests a correction and keeps the review open if the comment belongs to an open finding.
pub(crate) fn comment_refused(p: &mut Poster<'_>, card: &CardId, action: &ActionId, words: &str) -> bool {
    let n = p.card_ref(card.as_str()).and_then(|c| {
        let r = c.review.as_ref()?;
        r.raised.iter().find(|x| !x.resolved && x.action.as_ref() == Some(action)).map(|x| x.n)
    });
    let Some(n) = n else { return false };
    let seat = crate::messages::requests::primary(p, card);
    let text = format!(
        "Finding #{n}'s comment was refused: {words}. Read its summary and proof with `mork ctl findings {card} --full`. Reword it with `mork ctl reword {card} {n} --summary '<summary>' --proof '<proof>'` (either or both). The review card waits for it."
    );
    let request = crate::messages::requests::ask_agent(p, card, seat, "Reword a comment", &text);
    if let Some(mut c) = p.card(card)
        && let Some(r) = c.review.as_deref_mut()
    {
        r.reword.insert(n, RewordReply { action: action.clone(), request });
        p.put_card(c);
    }
    true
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
