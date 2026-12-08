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
    pub handoff: Option<crate::card::PendingRollover>,
}

/// One deliverable of a card, named by its foreman (fac-128), its tasks the plan its foreman posted
/// for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deliverable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<ApprovedPlan>,
    pub tasks: Vec<String>,
    /// The current task, as its index in `tasks`.
    pub current: usize,
    /// What its finished work left the next deliverable: files changed, helpers, invariants and gotchas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
    /// Its own whiteboard on a card cut into several (fac-964), dropped with the outline at a return to brief.
    #[serde(default, skip_serializing_if = "crate::whiteboard::Whiteboard::is_empty")]
    pub whiteboard: crate::whiteboard::Whiteboard,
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

// A card an older build saved holds one flat plan (fac-36): it loads as the whole card's.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedPlan {
    Deliverables {
        deliverables: Vec<Deliverable>,
        current: usize,
        #[serde(default)]
        handoff: Option<crate::card::PendingRollover>,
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
