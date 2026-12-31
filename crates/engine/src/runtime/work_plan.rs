use std::path::PathBuf;

use mork_core::reviews::rounds;
use mork_types::Sha;
use mork_types::card::{Card, Mode};
use mork_types::config::ProjectConfig;
use mork_types::review::Round;
use mork_types::work::Purpose;

use super::Engine;
use super::work::Plan;
use crate::git::mirror;
use crate::jobs::work::{BundleIn, Order, RebasePrevious};
use crate::paths::Home;
use crate::random;

/// What a round's clone holds of the round before, by the commits it needs beside its own.
#[derive(Default)]
pub(super) struct PreviousRound {
    /// That round's commit and the ref that keeps it.
    pub at: Option<(Sha, String)>,
    /// Bases that no commit of the two holds, each with its bundle's name and the ref it passes through.
    pub extra: Vec<(&'static str, Sha, &'static str)>,
    pub rebase: Option<RebasePrevious>,
    /// The round's commit doesn't hold its own base.
    pub unmerged: bool,
}

/// What the clone of a round whose commit doesn't hold its base says of the round before.
pub(super) const UNMERGED: &str = r#"{"status":"unmerged"}"#;

pub(super) struct Worktree {
    pub home: Home,
    pub card: Card,
    pub project: ProjectConfig,
    /// Mork's own program.
    pub bin: String,
    pub author: (String, String),
    /// The container that the work is done in; none for a candidate, which makes one of its own.
    pub contained: Option<super::container_work::Contained>,
}

impl Engine {
    pub(super) fn worktree(&self, purpose: &Purpose) -> Result<Worktree, String> {
        let c = self.card(purpose.card().ok_or("the work has no card")?)?;
        let project = self.project(&c.project)?;
        let home = self.opts.home.clone();
        let (name, email) = crate::seat_homes::git_user(self.ctx.config.git_author(Some(c.project.as_str())));
        let author = (name.to_owned(), email.to_owned());
        let contained = self.contained(purpose);
        Ok(Worktree { home, card: c, project, bin: self.ctx.bin.display().to_string(), author, contained })
    }
}

impl Worktree {
    pub(super) fn prepare(&self, purpose: &Purpose, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        if let Some(within) = &self.contained {
            return self.plan_contained(within, purpose, exports);
        }
        self.plan_apart(purpose, exports)
    }

    // On the jobs filesystem so launch can link the export without reading it.
    fn bundle_of(
        &self,
        project: &str,
        name: &str,
        commit: &str,
        exports: &mut Vec<PathBuf>,
    ) -> Result<(String, String), String> {
        let m = mirror::ensure(&self.home, project)?;
        let dir = self.home.bundle_exports();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let salt = random::salt().map_err(|e| e.to_string())?;
        let out = dir.join(format!("{name}-{salt}.bundle"));
        exports.push(out.clone());
        let r = mirror::bundle_out(&self.home, &m, name, commit, &out)?;
        Ok((out.display().to_string(), r))
    }

    /// The ref that a new clone at `at` starts at, and the base's tip that it has beside it: a later run's starts on its
    /// branch (fac-111).
    pub(super) fn start_of(&self, at: &str, branch: &str) -> (String, Option<&Sha>) {
        let review = self.card.mode == Mode::Review;
        let tip = self.card.base_tip.as_ref().filter(|t| !review && t.as_str() != at);
        let on = if review || tip.is_some() { branch } else { &self.project.base };
        (format!("refs/remotes/origin/{on}"), tip)
    }

    /// The commit that a capture's bundle starts past: the recovered fork point, else the card's.
    pub(super) fn past<'a>(&'a self, recover: Option<&'a Sha>) -> Result<&'a Sha, String> {
        let c = &self.card;
        Ok(recover.or(c.fork.as_ref()).or(c.base_tip.as_ref()).ok_or("the card has no fork point")?)
    }

    // A later round's clone keeps the round before it as `refs/rounds/<n>` (fac-251) and, when both
    // candidates hold their bases and the base moved, projects it as `refs/rounds/<n>-on-base` (fac-628).
    pub(super) fn previous_round(&self, round: &Round) -> Result<PreviousRound, String> {
        let c = &self.card;
        let Some(before) = rounds::previous(c, round.n) else { return Ok(PreviousRound::default()) };
        let into = rounds::round_ref(before.n);
        let mut out = PreviousRound { at: Some((before.commit.clone(), into.clone())), ..PreviousRound::default() };
        if before.base == round.base {
            return Ok(out);
        }
        let m = mirror::ensure(&self.home, &c.project)?;
        let holds = |at: &Sha, base: &Sha| mirror::is_ancestor(&self.home, &m, base.as_str(), at.as_str());
        let (has_prev, has_curr) = (holds(&before.commit, &before.base), holds(&round.commit, &round.base));
        if !has_prev && !holds(&round.commit, &before.base) {
            out.extra.push(("prev-base", before.base.clone(), "refs/mork/prev-base"));
        }
        if !has_curr && !holds(&before.commit, &round.base) {
            out.extra.push(("new-base", round.base.clone(), "refs/mork/new-base"));
        }
        // Without the new base inside the candidate, projecting onto it hides branch edits (fac-628).
        out.unmerged = !has_curr;
        if has_prev && has_curr {
            out.rebase = Some(RebasePrevious {
                prev_base: before.base.0.clone(),
                prev_ref: into,
                new_base: round.base.0.clone(),
                into: rounds::rebased_round_ref(before.n),
            });
        }
        Ok(out)
    }

    /// The ref that a bundle's import moves in the builder's clone: the base's, or the PR's head's own.
    pub(super) fn import_ref(&self, purpose: &Purpose) -> String {
        match purpose {
            Purpose::Bundle { base_in: Some(head), pushed: true, .. } => mork_core::queue::joins::pushed_ref(head),
            _ => format!("refs/remotes/origin/{}", self.project.base),
        }
    }

    // A job fetches the pinned commit from its `<what>.bundle` even if the mirror's refs move meanwhile.
    pub(super) fn bundle_in(
        &self,
        pl: &mut Plan,
        exports: &mut Vec<PathBuf>,
        what: &str,
        commit: &Sha,
        into: String,
    ) -> Result<BundleIn, String> {
        let c = &self.card;
        let (bundle, r) = self.bundle_of(&c.project, &format!("{}-{what}", c.id), commit.as_str(), exports)?;
        pl.copies.insert(format!("{what}.bundle"), bundle);
        Ok(BundleIn { bundle: format!("{what}.bundle"), r#ref: r, into })
    }

    /// The order for a candidate, with the head, the commit pushed last and `on` each `bundled` from the mirror.
    pub(super) fn candidate_order(
        &self,
        purpose: &Purpose,
        mut bundled: impl FnMut(&str, &Sha, String) -> Result<BundleIn, String>,
    ) -> Result<Order, String> {
        let Purpose::Candidate { card, head, on, pushed, .. } = purpose else {
            return Err("not a candidate".into());
        };
        let c = &self.card;
        let p = &self.project;
        let head = bundled("head", head, "refs/mork/head".into())?;
        let on = bundled("on", on, "refs/mork/on".into())?;
        let pushed = pushed.as_ref().map(|x| bundled("pushed", x, "refs/mork/pushed".into())).transpose()?;
        let branch = c.branch.clone().unwrap_or_else(|| card.as_str().to_owned());
        let dest = c.review.as_ref().and_then(|r| r.dest.clone()).filter(|dest| *dest != p.base);
        Ok(Order::Candidate {
            tracked: std::iter::once(p.base.clone()).chain(dest).collect(),
            local_base: local_base(c, &branch, &p.base),
            head,
            on,
            pushed,
            branch,
            base: p.base.clone(),
        })
    }
}

/// The local branch of the base that a clone gets beside `branch`. A review clone's remote branch is the candidate, not the
/// base (fac-165); no local base there, nor where the card's own branch has the base's name.
pub(super) fn local_base(c: &Card, branch: &str, base: &str) -> Option<String> {
    (c.mode != Mode::Review && branch != base).then(|| base.to_owned())
}
