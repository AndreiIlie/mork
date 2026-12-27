use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use mork_core::agents::closing;
use mork_core::decide::Event;
use mork_core::lifecycle::lookback::{unprepared, withdrawals};
use mork_core::messages::places::card_of;
use mork_types::card::Card;
use mork_types::lookback::{INPUT_FILE, Read, Run};
use mork_types::{AgentKey, CardId, ProjectId, Sha};
use serde_json::{Value, json};

use super::Engine;
use crate::git::{self, mirror};
use crate::jobs::mini::handed_inputs;

const CORRECTIONS_FILE: &str = "corrections.json";
// A contained look-back's inputs, beside its corrections in the card's work folder.
const CONTAINED_FILE: &str = "lookback.json";

/// The files that no turn of the look-back runs without in a container.
pub(super) fn required(run: &Run) -> &'static [&'static str] {
    if run.read == Read::Dream { &[CONTAINED_FILE, CORRECTIONS_FILE] } else { &[CONTAINED_FILE] }
}

impl Engine {
    /// Writes the inputs of the seat's contained look-back, unless they are there: every seat of the card reads the same.
    pub(super) fn prepare_lookback(&mut self, key: &AgentKey) -> Result<(), String> {
        let agent = self.state.agents.get(key).filter(|a| !closing::ending_turn(a));
        let card = agent.and_then(|a| card_of(&self.state, &a.place)).and_then(|id| self.state.cards.get(&id));
        let Some(c) = card.filter(|c| unprepared(c)) else { return Ok(()) };
        let Some(run) = &c.lookback else { return Ok(()) };
        let at = run.through.as_ref().ok_or("the look-back has no fixed commit yet")?;
        let work = self.opts.home.work();
        crate::seat_homes::mkdir(&work, Path::new(c.id.as_str())).map_err(|e| e.to_string())?;
        let to = Path::new(c.id.as_str()).join(CONTAINED_FILE);
        let from = self
            .write_inputs(c, run, at.as_str(), (&work, &to), &handed_inputs().join(CORRECTIONS_FILE))
            .map_err(|e| format!("the look-back's inputs couldn't be written: {e}"))?;
        let inputs = handed_inputs().join(CONTAINED_FILE).display().to_string();
        self.apply(&Event::LookbackPrepared { card: c.id.clone(), from, inputs });
        Ok(())
    }

    /// Writes a host look-back's inputs into its clone, `dir`.
    pub(super) fn write_lookback(&self, card: &Card, run: &Run, at: &str, dir: &Path) -> Result<Option<Sha>, String> {
        let path = Path::new(INPUT_FILE);
        if let Some(parent) = path.parent() {
            mork_sys::mkdir_beneath(dir, parent).map_err(|e| format!("{INPUT_FILE}: {e}"))?;
        }
        let corrections = self.opts.home.work().join(card.id.as_str()).join(CORRECTIONS_FILE);
        self.write_inputs(card, run, at, (dir, path), &corrections)
    }

    // Writes to `path` beneath `root`, naming the corrections where the seats read them, `corrections`.
    fn write_inputs(
        &self,
        card: &Card,
        run: &Run,
        at: &str,
        (root, path): (&Path, &Path),
        corrections: &Path,
    ) -> Result<Option<Sha>, String> {
        let mut inputs = json!({"read": run.read, "through": at, "started_ms": card.started_ms});
        if run.read == Read::Dream {
            inputs["last"] = json!(self.state.lookbacks.get(&card.project).and_then(|m| m.get(&Read::Dream)));
            let since = run.since_ms.ok_or("dream has no starting time for landed cards")?;
            inputs["corrections_since_ms"] = json!(since);
            self.write_corrections(card, since)?;
            inputs["corrections_file"] = json!(corrections.display().to_string());
        } else {
            inputs["open_cards"] = json!(self.open_cards(card));
        }
        if run.read == Read::Pulse {
            let since = run.ended_since_ms.ok_or("pulse has no starting time for ended cards")?;
            let ended = self.store.lookback_ends(&card.project, since, card.started_ms).map_err(|e| e.to_string())?;
            inputs["ended_since_ms"] = json!(since);
            inputs["ended_cards"] = json!(ended);
            inputs["tool_failures"] =
                json!(self.store.tool_failures(&card.project, since, card.started_ms).map_err(|e| e.to_string())?);
        }
        let from = match run.read {
            Read::Pulse | Read::DeepSweep => self.merged_inputs(card, run, at, &mut inputs)?,
            Read::Dream => None,
        };
        let bytes = serde_json::to_vec_pretty(&inputs).map_err(|e| e.to_string())?;
        mork_sys::write_beneath(root, path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(from)
    }

    fn merged_inputs(&self, card: &Card, run: &Run, at: &str, inputs: &mut Value) -> Result<Option<Sha>, String> {
        let landings = self.store.lookback_landings(&card.project).map_err(|e| e.to_string())?;
        let (mut placed, unplaced): (Vec<_>, Vec<_>) = landings.into_iter().partition(|l| l.after.is_some());
        let mut from = run.from.clone();
        if !placed.is_empty() {
            let home = &self.opts.home;
            let repo = mirror::ensure(home, &card.project)?;
            from = from.or_else(|| {
                let cutoff = run.since_ms?;
                placed
                    .iter()
                    .rev()
                    .filter(|l| l.time_ms < cutoff)
                    .filter_map(|l| l.after.as_deref())
                    .find(|sha| git::descends(home, &repo, sha, at) == Some(true))
                    .map(Sha::new)
            });
            let range = from.as_ref().map_or_else(|| at.to_owned(), |from| format!("{from}..{at}"));
            let revs = git::git(home, &repo, &["rev-list", "--end-of-options", &range, "--"], Duration::from_secs(20))?;
            let commits: BTreeSet<&str> = revs.lines().collect();
            placed.retain(|l| l.after.as_deref().is_some_and(|sha| commits.contains(sha)));
        }
        inputs["from"] = json!(from);
        inputs["since_ms"] = json!(run.since_ms);
        inputs["landings"] = json!(placed);
        inputs["unplaced_landings"] = json!(unplaced);
        Ok(from)
    }

    // Kept in the card's own work folder, never its clone: every wall shows every clone, and these are room words.
    fn write_corrections(&self, card: &Card, since: i64) -> Result<(), String> {
        let corrections = self.corrections(&card.project, since, card.started_ms)?;
        let root = self.opts.home.work();
        let rel = Path::new(card.id.as_str()).join(CORRECTIONS_FILE);
        crate::seat_homes::mkdir(&root, Path::new(card.id.as_str())).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&corrections).map_err(|e| e.to_string())?;
        mork_sys::write_beneath(&root, &rel, &bytes).map_err(|e| format!("{CORRECTIONS_FILE}: {e}"))
    }

    // The operator's corrections on each card landed in the window, leaving out cards with none.
    fn corrections(&self, project: &ProjectId, since: i64, until: i64) -> Result<Vec<Value>, String> {
        let landed = self.store.landed_between(project, since, until).map_err(|e| e.to_string())?;
        let ids: Vec<CardId> = landed.iter().map(|(card, _)| CardId::new(card.as_str())).collect();
        let mut withdrawn_by = withdrawals(&self.state, project, &ids);
        let mut out = Vec::new();
        for (card, landed_ms) in landed {
            let id = CardId::new(card.as_str());
            let withdrawn = withdrawn_by.remove(&id).unwrap_or_default();
            let declined = self.store.operator_declines(&card).map_err(|e| e.to_string())?;
            let said = self.store.operator_said(&card).map_err(|e| e.to_string())?;
            if withdrawn.is_empty() && declined.is_empty() && said.is_empty() {
                continue;
            }
            let title = self.state.board.get(&id).map(|b| b.title.as_str());
            out.push(json!({
                "card": card, "title": title, "landed_ms": landed_ms,
                "withdrawn": withdrawn, "declined": declined, "said": said,
            }));
        }
        Ok(out)
    }

    fn open_cards(&self, card: &Card) -> Vec<Value> {
        self.state
            .board
            .values()
            .filter(|b| b.project == card.project && b.file.starts_with("tasks/") && b.status != b.done_status)
            .map(|b| {
                json!({
                    "card": b.id, "title": b.title, "status": b.status,
                    "description": b.description, "acceptance": b.acceptance,
                })
            })
            .collect()
    }
}
