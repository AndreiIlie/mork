//! A card's plan (fac-36, fac-128): its deliverables, each with the tasks its foreman posted for it.

use serde::{Deserialize, Serialize};

/// A card's plan (fac-36, fac-128): its deliverables in order, the one being worked on now, and
/// each one's tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedPlan")]
pub struct Plan {
    pub deliverables: Vec<Deliverable>,
    /// The current deliverable, as its index in `deliverables`.
    pub current: usize,
    /// What the outline's recap hands the first deliverable's fresh session, kept from that recap on (fac-964).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
}

/// One deliverable of a card, named by its foreman (fac-128), its tasks the plan its foreman posted
/// for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deliverable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intent: String,
    /// Builder difficulty per topic recorded by the first session's `deliverables` cut (fac-982).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<crate::choice::Difficulty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<ApprovedPlan>,
    pub tasks: Vec<String>,
    /// The current task, as its index in `tasks`.
    pub current: usize,
    /// What its finished work left the next deliverable: files changed, helpers, invariants and gotchas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
}

/// The plan an approval covered, and the commit that finished its work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedPlan {
    pub text: String,
    pub approval: crate::card::Approval,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks: Vec<crate::reply::Risk>,
    pub verified: Option<crate::Sha>,
}

/// The one deliverable of a plan posted before any were cut, or saved before there were any.
pub const WHOLE_CARD: &str = "The whole card";

impl Plan {
    /// A plan of one deliverable, the whole card, holding these tasks.
    pub fn whole_card(tasks: Vec<String>, current: usize) -> Self {
        Self {
            deliverables: vec![Deliverable { name: WHOLE_CARD.to_owned(), tasks, current, ..Default::default() }],
            current: 0,
            handoff: None,
        }
    }

    /// The approved requirements in outline order, for specification and review prompts.
    pub fn approved_words(&self) -> String {
        use std::fmt::Write as _;
        let mut words = String::new();
        for d in &self.deliverables {
            if let Some(a) = &d.approved {
                let _ = writeln!(words, "\n## {}\n\n{}", d.name, a.text);
            }
        }
        words
    }

    /// The deliverable being worked on now.
    pub fn deliverable(&self) -> Option<&Deliverable> {
        self.deliverables.get(self.current)
    }
}

/// Reads an optional handoff string, also accepting the legacy `{next_difficulty, handoff}` object stored on
/// completed cards before fac-982.
pub fn handoff_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Text(String),
        Legacy { handoff: String },
    }
    Ok(Option::<Saved>::deserialize(d)?.map(|saved| match saved {
        Saved::Text(text) | Saved::Legacy { handoff: text } => text,
    }))
}

// A card an older build saved holds one flat plan (fac-36): it loads as the whole card's.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedPlan {
    Deliverables {
        deliverables: Vec<Deliverable>,
        current: usize,
        #[serde(default, deserialize_with = "handoff_text")]
        handoff: Option<String>,
    },
    Flat {
        tasks: Vec<String>,
        current: usize,
    },
}

impl From<SavedPlan> for Plan {
    fn from(saved: SavedPlan) -> Self {
        match saved {
            SavedPlan::Deliverables { deliverables, current, handoff } => Self { deliverables, current, handoff },
            SavedPlan::Flat { tasks, current } => Self::whole_card(tasks, current),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::card::Gates;
    use crate::choice::Difficulty;

    #[test]
    fn plan_and_gates_load_both_string_and_legacy_object_handoffs() -> Result<(), String> {
        let modern: Plan = serde_json::from_value(json!({
            "deliverables": [{"name": "Core", "intent": "Build core", "difficulty": "reasoning=3.5", "tasks": [], "current": 0}],
            "current": 0,
            "handoff": "Read src first."
        }))
        .map_err(|e| e.to_string())?;
        assert_eq!(modern.handoff.as_deref(), Some("Read src first."));
        assert_eq!(modern.deliverables[0].difficulty, Some(Difficulty::for_seat("builder", "reasoning=3.5")?));

        let legacy: Plan = serde_json::from_value(json!({
            "deliverables": [{"name": "Core", "intent": "Build core", "tasks": [], "current": 0}],
            "current": 0,
            "handoff": {"next_difficulty": "reasoning=3.5", "handoff": "Legacy handoff."}
        }))
        .map_err(|e| e.to_string())?;
        assert_eq!(legacy.handoff.as_deref(), Some("Legacy handoff."));
        assert_eq!(legacy.deliverables[0].difficulty, None);

        let modern_gates: Gates = serde_json::from_value(json!({
            "checking": null, "checked": null, "passed": null, "approved": null,
            "built_pending": false, "rollover": "Next handoff.", "slot_wait": null, "clean": true
        }))
        .map_err(|e| e.to_string())?;
        assert_eq!(modern_gates.rollover.as_deref(), Some("Next handoff."));

        let legacy_gates: Gates = serde_json::from_value(json!({
            "checking": null, "checked": null, "passed": null, "approved": null,
            "built_pending": false, "rollover": {"next_difficulty": "reasoning=3.5", "handoff": "Old rollover."},
            "slot_wait": null, "clean": true
        }))
        .map_err(|e| e.to_string())?;
        assert_eq!(legacy_gates.rollover.as_deref(), Some("Old rollover."));
        Ok(())
    }

    #[test]
    fn stored_card_ignores_retired_whiteboard_fields_and_keeps_approved_plan_text() -> Result<(), String> {
        let mut raw = serde_json::to_value(crate::card::Card::default()).map_err(|e| e.to_string())?;
        raw["whiteboard"] = json!({"layers": [{"name": "Service", "nodes": [{"name": "Legacy", "text": "Old"}]}]});
        raw["plan"] = json!({
            "deliverables": [{
                "name": "First",
                "intent": "Ship it",
                "tasks": [],
                "current": 0,
                "whiteboard": {"layers": [{"name": "UI", "nodes": [{"name": "Band", "text": "Old"}]}]},
                "approved": {
                    "text": "## Service\n\n### Plan\n\nApproved from board.",
                    "approval": {"by": "operator", "via": "approve", "at_ms": 42},
                    "verified": null
                }
            }],
            "current": 0
        });
        let card: crate::card::Card = serde_json::from_value(raw).map_err(|e| e.to_string())?;
        let approved = card
            .plan
            .as_ref()
            .and_then(|p| p.deliverables.first())
            .and_then(|d| d.approved.as_ref())
            .ok_or("missing approved plan")?;
        assert_eq!(approved.text, "## Service\n\n### Plan\n\nApproved from board.");
        let saved = serde_json::to_value(&card).map_err(|e| e.to_string())?;
        assert!(saved.get("whiteboard").is_none());
        assert!(saved["plan"]["deliverables"][0].get("whiteboard").is_none());
        Ok(())
    }
}
