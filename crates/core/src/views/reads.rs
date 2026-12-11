use mork_types::CardId;
use mork_types::action::{Action, ActionStatus};
use mork_types::ask::{Ask, AskKind};
use mork_types::card::{Card, Stage};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::lifecycle::facts::{clear, mode_word};
use crate::state::State;

// A card's brief as it stands: the draft, offered and waiting for approval, else the approved one, which says
// when its build started with nothing to clarify (fac-24, fac-597).
fn brief(run: Option<&Card>) -> Value {
    let Some(c) = run else { return Value::Null };
    let pending = c.stage == Stage::Brief && c.draft.is_some();
    let current = c.plan.as_ref().and_then(|plan| plan.deliverable());
    let approved = current.and_then(|d| d.approved.as_ref()).map(|a| &a.text);
    let Some(message) = (if pending { c.draft.as_ref() } else { approved.or(c.brief.as_ref()) }) else {
        return Value::Null;
    };
    let state = match (pending, clear(c)) {
        (true, _) => "waiting for approval",
        (false, true) => "nothing to clarify",
        (false, false) if approved.is_none() && current.is_some_and(|d| !d.intent.is_empty()) => "outline",
        (false, false) => "approved",
    };
    json!({"state": state, "message": message})
}

// The cards its run carries (fac-563), titled as their boards hold them.
fn carries(state: &State, run: Option<&mork_types::card::Card>) -> Vec<Value> {
    let all = run.map(|c| c.carries.as_slice()).unwrap_or_default();
    let title = |k: &mork_types::card::Carried| state.board.get(&k.id).map_or(k.title.clone(), |b| b.title.clone());
    all.iter().map(|k| json!({"card": k.id, "title": title(k)})).collect()
}

// A mixed-case review card is found by its exact spelling first, as `card_exact_or_lowercase` finds a run.
fn exact_or_lowercase(state: &State, card: &str) -> CardId {
    let exact = CardId::new(card);
    if state.board.contains_key(&exact) || state.cards.contains_key(&exact) {
        exact
    } else {
        CardId::new(card.to_lowercase())
    }
}

// `card.show <card>`: its board file's text and its run, each `null` when it has none; its plan texts only when `full`.
pub(super) fn card(state: &State, card: &str, full: bool) -> Decision {
    let id = exact_or_lowercase(state, card);
    let on_board = state.board.get(&id);
    let run = state.cards.get(&id);
    let (title, project) = match (on_board, run) {
        (Some(b), _) => (b.title.clone(), b.project.clone()),
        (None, Some(c)) => (c.title.clone(), c.project.clone()),
        (None, None) => return Decision::refused(format!("no card `{card}` on a board or in the state")),
    };
    let file = on_board
        .and_then(|b| crate::board::read(&b.text, &crate::board::writes::written(state, &b.project, &b.file)).ok());
    let (description, notes, acceptance) = match (&file, run) {
        (Some(f), _) => (f.body.clone(), f.notes.clone(), f.criteria.clone()),
        (None, Some(c)) => {
            (c.description.clone(), Vec::new(), c.acceptance.iter().map(|a| (false, a.clone())).collect())
        }
        (None, None) => (String::new(), Vec::new(), Vec::new()),
    };
    let acceptance: Vec<Value> =
        acceptance.into_iter().map(|(done, text)| json!({"text": text, "done": done})).collect();
    let asks: Vec<Value> = state
        .asks
        .values()
        .filter(|a| a.open && a.card.as_ref() == Some(&id))
        .map(|a| {
            let text = if full { ask_text(a, run) } else { a.text.clone() };
            json!({"id": a.id, "kind": crate::messages::asks::word(a.kind), "text": text, "place": a.place})
        })
        .collect();
    let run_json = run.map_or(Value::Null, |c| {
        json!({"run": c.run, "stage": c.stage.as_str(), "mode": mode_word(c.mode), "paused": c.paused,
               "head": c.head, "revisions": c.revisions, "closed": c.closed})
    });
    // A seat in its closing turn is ending: card.show lists the live ones (fac-417).
    let seats: Vec<Value> = super::place::seats(state, &id)
        .into_iter()
        .filter(|a| a.retiring.is_none())
        .map(|a| json!({"name": a.key, "role": a.role, "place": a.place}))
        .collect();
    let show = json!({
        "card": id.as_str(),
        "project": project,
        "title": title,
        "status": on_board.map(|b| b.status.clone()),
        "description": description,
        "notes": numbered(&notes),
        "acceptance": acceptance,
        "run": run_json,
        "carries": carries(state, run),
        "asks": asks,
        "brief": brief(run),
        "outline": run.and_then(|c| c.brief.as_ref()),
        "previous_plan": run.and_then(|c| c.previous_plan.as_ref()),
        "board": run.map_or_else(Vec::new, |c| c.whiteboard.ordered().layers),
        "deliverables": deliverables(run),
        "seats": seats,
        "delegated": run.is_some_and(|c| c.delegated),
        "self_sustained": run.is_some_and(|c| c.delegated && c.self_sustained),
        "visual": run.is_some_and(|c| c.visual),
    });
    Decision::ok(json!({"card.show": if full { show } else { compact(show) }}))
}

// The approval text ends with the mock link, if any, after the sketch already shown in the brief.
fn ask_text(ask: &Ask, run: Option<&Card>) -> String {
    if ask.kind == AskKind::ApproveBrief
        && let Some(sketch) = run.and_then(|c| c.sketch.as_ref())
        && let Some((label, suffix)) = ask.text.split_once(&format!("\n\n{}", sketch.words()))
    {
        return format!("{label}{suffix}");
    }
    ask.text.clone()
}

// A compact `card.show` leaves out the plan texts and handoffs, which a seat's prompt carries (fac-897).
fn compact(mut show: Value) -> Value {
    let Some(o) = show.as_object_mut() else { return show };
    o.remove("outline");
    o.remove("previous_plan");
    if let Some(brief) = o.get_mut("brief").and_then(Value::as_object_mut) {
        brief.remove("message");
    }
    bare(o.get_mut("board"));
    let deliverables = o.get_mut("deliverables").and_then(Value::as_array_mut).into_iter().flatten();
    for d in deliverables.filter_map(Value::as_object_mut) {
        d.remove("handoff");
        bare(d.get_mut("board"));
    }
    show
}

// A board without its nodes' texts: a deliverable's are its plan's (fac-964), which a compact answer leaves out.
fn bare(board: Option<&mut Value>) {
    let layers = board.and_then(Value::as_array_mut).into_iter().flatten();
    for node in layers.filter_map(|l| l.get_mut("nodes")?.as_array_mut()).flatten() {
        if let Some(n) = node.as_object_mut() {
            n.remove("text");
        }
    }
}

// Each note with its number, the oldest's #1, which `card.change --withdraw` takes (fac-347).
fn numbered(notes: &[String]) -> Vec<Value> {
    let total = notes.len();
    let at = |i| mork_types::decisions::number(total, i);
    notes.iter().enumerate().map(|(i, text)| json!({"number": at(i), "text": text})).collect()
}

// Its deliverables in order (fac-128), each with the number the plan's commands take it by, its
// tasks, its current task's number (none before it has tasks), and whether it is worked on now.
fn deliverables(run: Option<&Card>) -> Value {
    let Some((c, plan)) = run.and_then(|c| Some((c, c.plan.as_ref()?))) else { return json!([]) };
    let one = |(i, d): (usize, &mork_types::card::Deliverable)| {
        let board = crate::lifecycle::whiteboard::board_of(c, i).ordered().layers;
        let task = (!d.tasks.is_empty()).then_some(d.current + 1);
        let approved = d.approved.as_ref().map(|a| {
            let mut metadata = json!({"approval": a.approval, "verified": a.verified});
            if !a.risks.is_empty() {
                metadata["risks"] = json!(a.risks);
            }
            metadata
        });
        json!({"n": i + 1, "name": d.name, "intent": d.intent, "approved": approved, "tasks": d.tasks, "task": task, "current": i == plan.current, "handoff": d.handoff, "board": board})
    };
    plan.deliverables.iter().enumerate().map(one).collect()
}

/// `projects`: each project's name, base, board prefix, where it lives, and its auto switch (fac-233).
pub(super) fn projects(state: &State, ctx: Ctx<'_>) -> Decision {
    let config = ctx.config;
    let spare = crate::lifecycle::trigger::auto_headroom(state, ctx).map(|quota| quota.spare);
    let list: Vec<Value> = config
        .ordered_projects()
        .filter_map(|n| config.projects.get(n).map(|p| (n, p)))
        .map(|(name, p)| {
            let prefix = state.world.board_prefixes.get(name).cloned().or_else(|| {
                state.board.values().find(|b| &b.project == name && !b.prefix.is_empty()).map(|b| b.prefix.clone())
            });
            let auto = json!({"on": crate::messages::auto::on(state, name)});
            let live = crate::lifecycle::lookback::live(state, name);
            let passes = mork_types::lookback::Read::ALL.map(|read| {
                let config = p.passes.get(&read).cloned().unwrap_or_default();
                let last = state.lookbacks.get(name).and_then(|rows| rows.get(&read));
                let running = live.filter(|(_, active)| *active == read).map(|(id, _)| id);
                if config.mode == mork_types::lookback::Trigger::Auto {
                    let mut row = json!({"read": read, "mode": config.mode, "last": last, "running": running});
                    crate::lifecycle::trigger::progress(state, name, read, ctx).record(&mut row, spare);
                    return row;
                }
                json!({"read": read, "mode": config.mode, "landings": config.landings, "edits": config.edits,
                    "notes": config.notes, "days": config.days, "last": last, "running": running})
            });
            json!({"passes": passes, "name": name, "base": p.base, "prefix": prefix, "local": !p.forge.hosted(), "forge": p.forge.project_view(), "auto": auto})
        })
        .collect();
    Decision::ok(json!({"projects": {"projects": list}}))
}

/// `prs <project>`: a Bitbucket project's open PRs as the poller last read them (fac-28).
pub(super) fn prs(state: &State, project: &str, ctx: Ctx<'_>) -> Decision {
    let Some(cfg) = ctx.config.projects.get(project) else {
        return Decision::refused(format!("no project `{project}`"));
    };
    if !cfg.forge.hosted() {
        return Decision::refused(format!("{project}'s forge is local: it has no PRs"));
    }
    let Some(read) = state.world.open_prs.get(project) else {
        return Decision::refused(format!(
            "{project}'s open PRs aren't read yet: the poller reads them soon after a start"
        ));
    };
    let list: Vec<Value> = read
        .iter()
        .map(|p| {
            json!({"pr": p.pr, "title": p.title, "author": p.author, "source": p.branch, "destination": p.dest,
                   "updated": p.updated, "link": p.link})
        })
        .collect();
    Decision::ok(json!({"prs": {"project": project, "prs": list}}))
}

fn number(a: &Action) -> u64 {
    a.id.as_str().strip_prefix("act-").and_then(|n| n.parse().ok()).unwrap_or(u64::MAX)
}

/// `actions`: every action not done, oldest first; a held one with its words and its ask.
/// Dropped ones are only counted.
pub(super) fn actions(state: &State) -> Decision {
    let mut open: Vec<&Action> = state
        .actions
        .values()
        .filter(|a| matches!(a.status, ActionStatus::Pending | ActionStatus::Started | ActionStatus::Held))
        .collect();
    open.sort_by_key(|a| number(a));
    let list: Vec<Value> = open
        .into_iter()
        .map(|a| {
            let kind = serde_json::to_value(&a.what).ok().and_then(|v| v.get("kind").cloned());
            let ask = state.asks.values().find(|x| x.open && x.action.as_ref() == Some(&a.id)).map(|x| x.id.clone());
            json!({"id": a.id, "kind": kind, "status": a.status, "target": crate::decide::actions::words(&a.what),
                   "card": a.what.card(), "words": a.words, "ask": ask, "attempts": a.attempts,
                   "cancelled": a.cancelled})
        })
        .collect();
    let dropped = state.actions.values().filter(|a| a.status == ActionStatus::Dropped).count();
    Decision::ok(json!({"actions": {"actions": list, "dropped": dropped}}))
}

#[cfg(test)]
mod tests {
    use mork_types::CardId;
    use mork_types::ask::{Ask, AskKind, Color};
    use mork_types::card::{Approval, ApprovedVia, Card, Mode, Sketch, Stage};
    use mork_types::plan::{ApprovedPlan, Deliverable, Plan};
    use mork_types::state::Sender;
    use serde_json::{Value, json};

    use crate::state::State;

    fn state(approved_current: bool) -> State {
        let approved = ApprovedPlan {
            text: "The approved plan".into(),
            approval: Approval { by: Sender::Operator, via: ApprovedVia::Approve, at_ms: 7 },
            risks: Vec::new(),
            verified: None,
        };
        let first = Deliverable {
            name: "First".into(),
            approved: Some(approved),
            handoff: Some("What it left".into()),
            ..Deliverable::default()
        };
        let sketch = Sketch { changes: vec!["The change".into()], code_shape: vec!["The code".into()] };
        let mut current = Deliverable { name: "Second".into(), ..Deliverable::default() };
        if approved_current {
            current.approved =
                first.approved.clone().map(|plan| ApprovedPlan { text: "The active plan".into(), ..plan });
        }
        let card = Card {
            id: CardId::new("fac-1"),
            project: "mork".into(),
            mode: Mode::Full,
            stage: if approved_current { Stage::Build } else { Stage::Brief },
            brief: Some("The outline".into()),
            draft: (!approved_current).then(|| format!("{}\n\nThe draft", sketch.words())),
            previous_plan: Some("The previous plan".into()),
            plan: Some(Plan { deliverables: vec![first, current], current: 1, handoff: None }),
            sketch: Some(sketch.clone()),
            ..Card::default()
        };
        let mut state = State::default();
        if !approved_current {
            let ask = Ask::new(
                "fac-1/approve-brief/1".into(),
                "fac-1",
                Some(card.id.clone()),
                AskKind::ApproveBrief,
                Color::Yellow,
                &format!("Approve Second\n\n{}\n\nmock: http://fac-1.localhost:40000/", sketch.words()),
            );
            state.asks.insert(ask.id.clone(), ask);
        }
        state.cards.insert(card.id.clone(), card);
        state
    }

    fn show(full: bool, approved_current: bool) -> Value {
        let d = super::card(&state(approved_current), "fac-1", full);
        d.answer.and_then(Result::ok).unwrap_or_default()["card.show"].clone()
    }

    #[test]
    fn a_compact_card_leaves_out_its_plan_texts_and_handoffs() {
        let compact = show(false, false);
        for gone in ["/outline", "/previous_plan", "/brief/message", "/deliverables/0/approved/text"] {
            assert_eq!(compact.pointer(gone), None, "{gone}");
        }
        assert_eq!(compact.pointer("/deliverables/0/handoff"), None);
        assert_eq!(compact.pointer("/brief/state"), Some(&json!("waiting for approval")));
        assert_eq!(compact.pointer("/deliverables/0/approved/approval/at_ms"), Some(&json!(7)));
        assert!(compact["asks"][0]["text"].as_str().is_some_and(|text| text.contains("The change")));
    }

    #[test]
    fn a_full_card_shows_only_the_current_deliverables_plan_text() {
        let draft = show(true, false);
        assert_eq!(draft["brief"]["message"], "What changes\n- The change\n\nCode shape\n- The code\n\nThe draft");
        assert_eq!(draft["asks"][0]["text"], "Approve Second\n\nmock: http://fac-1.localhost:40000/");

        let approved = show(true, true);
        assert_eq!(approved["brief"]["message"], "The active plan");
        assert_eq!(approved["brief"]["state"], "approved");
        assert_eq!(approved.pointer("/deliverables/1/approved/text"), None);

        for full in [draft, approved] {
            assert_eq!(full["outline"], "The outline");
            assert_eq!(full["previous_plan"], "The previous plan");
            assert_eq!(full["deliverables"][0]["handoff"], "What it left");
            assert_eq!(full["deliverables"][0]["approved"]["approval"]["at_ms"], 7);
            assert_eq!(full.pointer("/deliverables/0/approved/text"), None);
        }
    }
}
