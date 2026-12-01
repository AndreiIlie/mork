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
}

/// The plan an approval covered, and the commit through which its owner’s work was verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedPlan {
    pub text: String,
    pub approval: crate::card::Approval,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks: Vec<crate::reply::Risk>,
    pub verified: Option<crate::Sha>,
}

/// A builder’s assignment survives retries until its captured work is verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub request: u64,
    pub builder: crate::AgentKey,
    pub deliverable: String,
    pub start: Option<crate::Sha>,
    /// Unanswered requests to the foreman, newest last. A nested request from another turn has no assignment credit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<BuilderQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clarifications: Vec<Clarification>,
    pub reported: Option<crate::JobId>,
    pub captured: Option<crate::Sha>,
}

/// A pending question and whether its answer belongs to the current assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuilderQuestion {
    pub seq: u64,
    pub assigned: bool,
}

/// The messages a writable turn needs together, retained until the assignment ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clarification {
    pub question: u64,
    pub answer: u64,
    /// An accepted reply from the assigned writer has covered this answer.
    pub applied: bool,
}

/// The one deliverable of a plan posted before any were cut, or saved before there were any.
pub const WHOLE_CARD: &str = "The whole card";

impl Plan {
    /// A plan of one deliverable, the whole card, holding these tasks.
    pub fn whole_card(tasks: Vec<String>, current: usize) -> Self {
        Self {
            deliverables: vec![Deliverable { name: WHOLE_CARD.to_owned(), tasks, current, ..Default::default() }],
            current: 0,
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
    Deliverables { deliverables: Vec<Deliverable>, current: usize },
    Flat { tasks: Vec<String>, current: usize },
}

impl From<SavedPlan> for Plan {
    fn from(saved: SavedPlan) -> Self {
        match saved {
            SavedPlan::Deliverables { deliverables, current } => Self { deliverables, current },
            SavedPlan::Flat { tasks, current } => Self::whole_card(tasks, current),
        }
    }
}
