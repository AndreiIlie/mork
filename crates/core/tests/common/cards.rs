use mork_core::decide::{Decision, Event, Intent};
use mork_types::CardId;
use mork_types::action::ActionWhat;
use mork_types::card::Stage;
use mork_types::state::Sender;
use mork_types::work::{PrSeen, PrState, Purpose};
use serde_json::{Value, json};

use super::{Sim, reply};

impl Sim {
    pub fn through_brief(&mut self, card: &str, project: &str) {
        self.through_approval(card, project);
    }

    pub fn through_approval(&mut self, card: &str, project: &str) {
        self.board(card, project);
        self.operator(json!({"start": {"card": card, "difficulty": "3.5"}})).unwrap();
        self.settle_actions();
        let id = self.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == card))[0].clone();
        self.end_job(&id, json!({}));
        self.settle_actions();
        assert_eq!(self.stage(card), Stage::Brief);
        let mut recap = reply("brief-ready", "The plan");
        recap["hand"]["message"] = json!("- where: src\n---\nThe plan.");
        self.recap(card, recap);
        self.operator(json!({"approve": {"card": card}})).unwrap();
        self.settle_actions();
        assert_eq!(self.stage(card), Stage::Build);
    }

    /// Outlines one deliverable for fixtures whose recap needs a plan.
    pub fn outline(&mut self, card: &str) {
        if self.card(card).plan.is_some() {
            return;
        }
        let from = Sender::Agent(format!("{card}/builder").into());
        self.cmd(from, json!({"deliverables": {"card": card, "names": ["Implementation | Implement the change"]}}))
            .unwrap();
    }

    /// The card leaves Spec: its builder cuts one deliverable where the card has none and recaps the outline, and the
    /// operator approves it, so a fresh session plans the first deliverable.
    pub fn outline_approved(&mut self, card: &str) {
        self.outline(card);
        self.turn(&format!("{card}/builder"), super::outline_recap());
        self.operator(json!({"approve": {"card": card}})).unwrap();
        self.settle_actions();
        assert!(self.card(card).approval.is_some(), "the outline's approve didn't take");
    }

    /// The card's builder recaps its current deliverable's plan, the card's outline approved first where it is in Spec.
    /// A plan is its board (fac-964): where that board is empty the recap's message is drawn as its one node.
    pub fn recap(&mut self, card: &str, recap: Value) -> Decision {
        if self.card(card).approval.is_none() {
            self.outline_approved(card);
        }
        self.draw(card, recap["hand"]["message"].as_str().unwrap_or("The plan."));
        self.turn(&format!("{card}/builder"), recap)
    }

    /// Draws `text` as the one node of the board the card's current plan is, where that board holds none.
    pub fn draw(&mut self, card: &str, text: &str) {
        let c = self.card(card);
        let own = c.plan.as_ref().filter(|p| p.deliverables.len() > 1).and_then(|p| p.deliverable());
        let board = own.map_or(&c.whiteboard, |d| &d.whiteboard);
        // A board a test drew itself stays; the fixture's own node follows the newest recap, as after a return to brief.
        let fixture = |l: &mork_types::whiteboard::Layer| {
            l.name == "Service" && matches!(l.nodes.as_slice(), [n] if n.name == "Plan" && n.text != text)
        };
        if !board.is_empty() && !matches!(board.layers.as_slice(), [l] if fixture(l)) {
            return;
        }
        let from = Sender::Agent(format!("{card}/builder").into());
        self.cmd(from, json!({"board.write": {"card": card, "layer": "Service", "node": "Plan", "text": text}}))
            .unwrap();
    }

    /// What the fixture's one node makes of a plan's recap message: the board's text, the plan every reader gets.
    pub fn drawn(text: &str) -> String {
        format!("### Service\n\n#### Plan\n\n{}", text.trim())
    }

    /// The card's builder ends `built` on head `head`, forked from `fork`.
    pub fn built(&mut self, card: &str, head: &str, fork: &str) {
        self.turn(&format!("{card}/builder"), reply("built", "Built"));
        self.take(card, head, fork, &["src/a.rs"]);
    }

    /// The fix requests a failed round made waits for its proofs, copied into the card's clone.
    pub fn proofs_copied(&mut self) {
        let copies: Vec<(CardId, u32)> = self
            .intents
            .iter()
            .filter_map(|i| match i {
                Intent::CopyProofs { review, round, .. } => Some((review.clone(), *round)),
                _ => None,
            })
            .collect();
        assert!(!copies.is_empty(), "no proofs to copy");
        self.intents.retain(|i| !matches!(i, Intent::CopyProofs { .. }));
        for (review, round) in copies {
            self.apply(Event::ProofsCopied { review, round, result: Ok(1) });
        }
        self.settle_actions();
    }

    /// The id of the review card verifying our card.
    pub fn review_card(&self, card: &str) -> String {
        format!("branch-{}-{card}", self.card(card).project)
    }

    /// The card's review round asked: its review card's clone made, its foreman owed a turn.
    pub fn round_asked(&mut self, card: &str) {
        let rc = self.review_card(card);
        let ids = self.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == rc));
        assert_eq!(ids.len(), 1, "no review clone of {rc}; jobs {:?}", self.pending_jobs());
        self.end_job(&ids[0], json!({}));
        self.settle_actions();
        assert!(self.owed(&format!("{rc}/foreman")), "{rc}'s foreman isn't asked for its round");
    }

    /// The review card's foreman ends its round, having verified and resolved the fixes of its findings numbered
    /// `fixed`: `review-pass`, or `review-fail` with `findings`.
    pub fn round_ends(&mut self, card: &str, fixed: &[u64], findings: &[Value]) -> Decision {
        self.round_rated(card, fixed, findings, json!("reasoning=3.0"))
    }

    /// `round_ends`, a `review-fail` rating the builder's fix `fix`.
    pub fn round_rated(&mut self, card: &str, fixed: &[u64], findings: &[Value], fix: Value) -> Decision {
        let rc = self.review_card(card);
        let resolves: Vec<Value> = fixed.iter().map(|n| json!({"resolve": {"card": rc, "n": n}})).collect();
        let mut r = reply(if findings.is_empty() { "review-pass" } else { "review-fail" }, "The round");
        r["findings"] = json!(findings);
        if !findings.is_empty() {
            r["fix_difficulty"] = fix;
        }
        let d = self.turn_sending(&format!("{rc}/foreman"), &resolves, r);
        self.settle_actions();
        d
    }

    /// The card's PR read by the poller on its pushed head, with the operator's approval standing or not.
    pub fn pr_read(&mut self, card: &str, approved: bool) -> Decision {
        let c = self.card(card);
        let head = c.pushed.clone().unwrap();
        let seen = PrSeen {
            pr: c.pr.unwrap(),
            state: PrState::Open,
            head,
            approved,
            merge_parents: Vec::new(),
            merge_commit: None,
            dest: Some("master".into()),
        };
        self.apply(Event::PrRead { card: c.id, seen, before_merge: false })
    }

    /// Whether the card has entered the merge queue's landing or its PR's publication: any base move, push, PR opening
    /// or merge.
    pub fn landing_asked(&self, card: &str) -> bool {
        self.has_action(|w| match w {
            ActionWhat::MoveBase { card: c, .. }
            | ActionWhat::Push { card: c, .. }
            | ActionWhat::OpenPr { card: c, .. }
            | ActionWhat::Merge { card: c, .. } => c.as_str() == card,
            _ => false,
        })
    }
}
