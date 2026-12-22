use mork_types::action::{Action, ActionStatus, ActionWhat, RewordReply};
use mork_types::card::{Card, Mode, Stage};
use mork_types::review::Raised;
use mork_types::state::{AgentStatus, MessageKind, Sender};
use mork_types::{ActionId, CardId};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::lifecycle::card_exact_or_lowercase;
use crate::post::Poster;
use crate::state::State;

pub(super) fn respond(
    state: &State,
    from: &Sender,
    card: &CardId,
    (n, text, dropped): (u64, &str, bool),
    ctx: Ctx<'_>,
) -> Decision {
    let Some(mut c) =
        card_exact_or_lowercase(state, card).filter(|c| c.mode == Mode::Review && c.review.is_some()).cloned()
    else {
        return Decision::refused(format!("{card} isn't a review card"));
    };
    let id = c.id.clone();
    if !dropped
        && let Ok(n) = u32::try_from(n)
        && let Some(request) = c.review.as_ref().and_then(|r| r.reword.get(&n)).cloned()
        && state.actions.get(&request.action).is_some_and(|a| matches!(a.what, ActionWhat::ReplyComment { .. }))
    {
        return replace_recheck(state, from, c, &request, text.trim(), ctx);
    }
    let checked = super::findings::current(state, from, &c).and_then(|()| eligible(&c, from, n, text, dropped));
    let threadless = match checked {
        Ok(threadless) => threadless,
        Err(words) => return Decision::refused(words),
    };
    if threadless {
        return drop_threadless(state, from, c, n, text.trim(), ctx);
    }
    let Some(pr) = c.pr else { return Decision::refused("the finding has no PR") };
    let Some(commit) = c.head.clone() else { return Decision::refused("the review has no head") };
    let Some(r) = c.review.as_deref_mut() else { return Decision::refused("the card has no review") };
    let Some(f) = r.raised.iter_mut().find(|f| u64::from(f.n) == n) else {
        return Decision::refused("no such finding");
    };
    let Some(comment) = f.comment else { return Decision::refused("the finding has no comment") };
    let repo = crate::queue::pr::repo_of(&c, ctx.config);
    let mut p = Poster::for_ctx(state, ctx);
    let what = ActionWhat::ReplyComment {
        card: id.clone(),
        pr,
        comment,
        commit,
        body: text.trim().into(),
        repo,
        recheck: None,
    };
    let action = p.act_as(what, true);
    remember(&mut c, n, &action, dropped);
    p.put_card(c);
    p.journal(
        if dropped { "review.resolved" } else { "review.answered" },
        Some(id.as_str()),
        json!({"n": n, "from": from.label(), "dropped": dropped, "action": action}),
    );
    let name = if dropped { "resolve" } else { "answer" };
    let mut d = Decision::ok(json!({name: {"card": id, "n": n, "action": action}}));
    p.finish(&mut d);
    d
}

fn replace_recheck(
    state: &State,
    from: &Sender,
    mut c: Card,
    request: &RewordReply,
    text: &str,
    ctx: Ctx<'_>,
) -> Decision {
    let Some(mut reply) = state.actions.get(&request.action).map(|a| a.what.clone()) else {
        return Decision::refused("the refused recheck reply is no longer available");
    };
    let Some(f) = current_recheck(&c, &reply) else {
        return Decision::refused("the refused recheck reply is no longer current");
    };
    if super::findings::seat_name(&c, from) != Some(f.by.as_str()) || !received(state, from, request.request) {
        return Decision::refused("reword the still-open reply in the reviewer's turn that received the request");
    }
    if text.is_empty() {
        return Decision::refused("a reply needs the reviewer's words");
    }
    let ActionWhat::ReplyComment { body, commit, .. } = &mut reply else {
        return Decision::refused("the refused action isn't a reply");
    };
    *body = super::findings::still_open_body(commit, text);
    let (id, n) = (c.id.clone(), f.n);
    let Some(r) = c.review.as_deref_mut() else { return Decision::refused("the card has no review") };
    r.reword.remove(&n);
    let mut p = Poster::for_ctx(state, ctx);
    p.put_card(c);
    let action = super::findings::comment(&mut p, reply, false);
    let mut d = Decision::ok(json!({"answer": {"card": id, "n": n, "action": action}}));
    p.finish(&mut d);
    d
}

fn received(state: &State, from: &Sender, seq: u64) -> bool {
    let Sender::Agent(key) = from else { return false };
    let Some(AgentStatus::Working { job }) = state.agents.get(key).map(|a| &a.status) else { return false };
    state.jobs.get(job).and_then(|j| j.seen).is_some_and(|seen| seen > seq)
}

fn current_recheck<'a>(c: &'a Card, reply: &ActionWhat) -> Option<&'a Raised> {
    let ActionWhat::ReplyComment { pr, comment, commit, recheck: Some(source), .. } = reply else { return None };
    let review = c.review.as_deref()?;
    let round = review.rounds.last()?;
    if c.stage != Stage::Review
        || c.landing.is_some()
        || !super::gate::entry(c)
        || c.pr != Some(*pr)
        || c.head.as_ref() != Some(commit)
        || review.finished.as_ref().is_none_or(|f| f.head != *commit || f.on != source.base)
        || c.run != source.run
        || round.n != source.round
        || round.is_pending()
    {
        return None;
    }
    review.open_findings().find(|f| f.n == source.finding && f.comment == Some(*comment))
}

fn eligible(c: &Card, from: &Sender, n: u64, text: &str, dropped: bool) -> Result<bool, String> {
    let f = c
        .review
        .as_ref()
        .and_then(|r| r.raised.iter().find(|f| u64::from(f.n) == n))
        .ok_or_else(|| format!("{} has no finding #{n}", c.id))?;
    if text.trim().is_empty() {
        return Err("a reply needs the reviewer's words".into());
    }
    if f.resolved {
        return Err(format!("finding #{n} is already resolved"));
    }
    if !dropped && f.answer.is_some() {
        return Err(format!("finding #{n} already has its one answer; later replies may still justify dropping it"));
    }
    let seat = super::findings::seat_name(c, from);
    // A PR finding whose comment never posted has no thread to reply on (fac-929).
    let unposted = c.pr.is_some() && f.comment.is_none();
    let threadless =
        dropped && (unposted || super::gate::branch_gate(c) || super::findings::foreman_can_drop(c, seat, f));
    let pr_withdrawal = dropped && c.pr.is_some() && seat == Some(f.by.as_str());
    let needs_thread = !threadless && !pr_withdrawal;
    if needs_thread && !f.thread.as_ref().is_some_and(|t| !t.replies.is_empty()) {
        return Err(format!("no person's reply was read on finding #{n}'s thread"));
    }
    Ok(threadless)
}

// Closes a finding with no thread in place, posting nothing; a PR card waiting on its reword completes
// once its other comments post.
fn drop_threadless(state: &State, from: &Sender, mut c: Card, n: u64, words: &str, ctx: Ctx<'_>) -> Decision {
    let id = c.id.clone();
    let Some(r) = c.review.as_deref_mut() else { return Decision::refused("the card has no review") };
    let Some(f) = r.raised.iter_mut().find(|f| u64::from(f.n) == n) else {
        return Decision::refused("no such finding");
    };
    let by = f.by.clone();
    f.resolved = true;
    f.dropped_words = Some(words.to_owned());
    let rewording = r.reword.remove(&f.n).is_some();
    let mut p = Poster::for_ctx(state, ctx);
    p.put_card(c);
    let data = json!({"n": n, "by": by, "from": from.label(), "dropped": true, "words": words});
    p.journal("review.resolved", Some(id.as_str()), data);
    if rewording {
        super::results::done_once_posted(&mut p, &id, ctx);
    }
    let mut d = Decision::ok(json!({"resolve": {"card": id, "n": n, "dropped": true}}));
    p.finish(&mut d);
    d
}

fn remember(c: &mut Card, n: u64, action: &ActionId, dropped: bool) {
    let Some(r) = c.review.as_deref_mut() else { return };
    if let Some(f) = r.raised.iter_mut().find(|f| u64::from(f.n) == n) {
        if dropped {
            f.dropped = Some(action.clone());
            f.resolved = true;
            r.reword.remove(&f.n);
        } else {
            f.answer = Some(action.clone());
        }
    }
    r.comments.push(action.clone());
}

pub(super) fn replied(p: &mut Poster<'_>, id: &CardId, action: &ActionId, ctx: Ctx<'_>) {
    let Some(c) = p.card(id) else { return };
    let dropped = c.review.as_ref().and_then(|r| r.raised.iter().find(|f| f.dropped.as_ref() == Some(action)));
    if let Some(f) = dropped
        && f.thread.as_ref().is_none_or(|t| t.resolved.is_none())
        && let Some(comment) = f.comment
    {
        super::findings::thread(p, &c, comment, ctx);
    }
}

/// Returns rejected reviewer words without counting an answer or closing its finding (fac-448).
pub(crate) fn rejected(p: &mut Poster<'_>, id: &CardId, a: &Action, words: &str, ctx: Ctx<'_>) -> bool {
    if matches!(a.what, ActionWhat::ReplyComment { recheck: Some(_), .. }) {
        refused_recheck(p, id, a, words, ctx);
        return true;
    }
    let action = &a.id;
    let Some(mut c) = p.card(id) else { return false };
    let Some(r) = c.review.as_deref_mut() else { return false };
    let Some(f) = r.raised.iter_mut().find(|f| f.answer.as_ref() == Some(action) || f.dropped.as_ref() == Some(action))
    else {
        return false;
    };
    if f.answer.as_ref() == Some(action) {
        f.answer = None;
    } else {
        f.dropped = None;
        f.resolved = false;
    }
    let (by, n, underway) = (f.by.clone(), f.n, r.open().map(|o| o.n));
    p.put_card(c);
    drop_refused(p, a.clone(), words);
    let key = mork_types::AgentKey::new(format!("{id}/{by}"));
    if let Some(who) = crate::messages::places::who_of(p.state, &key) {
        let kind = if underway.is_some() { MessageKind::Request } else { MessageKind::Update };
        let text = format!(
            "Finding #{n}'s reply was refused: {words}. Nothing was posted or counted. Reword it with the same command in a turn of the round under way; if that round ended, reword it when the next round asks you to verify this finding."
        );
        let seq = p.post(who.place.as_str(), Sender::Engine, Some(&by), kind, "Reword the thread reply", &text);
        if let Some(round) = underway {
            super::retire::mark_last(p, round);
        }
        if underway.is_some() && !p.deliver(&who, &Sender::Engine, seq) {
            p.wake(&who, &Sender::Engine);
        }
    }
    super::results::done_once_posted(p, id, ctx);
    true
}

fn refused_recheck(p: &mut Poster<'_>, id: &CardId, a: &Action, words: &str, ctx: Ctx<'_>) {
    drop_refused(p, a.clone(), words);
    if let Some(mut c) = p.card(id)
        && let Some(f) = current_recheck(&c, &a.what)
        && let Some(who) =
            crate::messages::places::who_of(p.state, &mork_types::AgentKey::new(format!("{id}/{}", f.by)))
    {
        let n = f.n;
        let text = format!(
            "Finding #{n}'s still-open reply was refused: {words}. Use `mork ctl answer {id} {n} '<updated explanation>'` to replace it on the same thread. The engine includes the “Still open at” heading."
        );
        let seq = p.post(
            who.place.as_str(),
            Sender::Engine,
            Some(who.seat.as_str()),
            MessageKind::Request,
            "Reword the still-open reply",
            &text,
        );
        if let Some(r) = c.review.as_deref_mut() {
            r.reword.insert(n, RewordReply { action: a.id.clone(), request: seq });
        }
        p.put_card(c);
        p.wake(&who, &Sender::Engine);
    }
    super::results::done_once_posted(p, id, ctx);
}

fn drop_refused(p: &mut Poster<'_>, mut a: Action, words: &str) {
    a.status = ActionStatus::Dropped;
    a.words = Some(words.to_owned());
    a.done_ms = Some(p.now);
    p.put_action(a);
}
