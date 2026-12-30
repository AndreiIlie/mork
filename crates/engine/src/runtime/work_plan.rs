use std::path::PathBuf;

use mork_core::reviews::rounds;
use mork_types::card::{Card, Mode};
use mork_types::config::ProjectConfig;
use mork_types::job::JobKind;
use mork_types::review::Round;
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};

use super::Engine;
use super::work::{Plan, fresh_dir, json_of, plan};
use crate::git::mirror;
use crate::jobs::work::{BundleIn, Order, REBASED, RebasePrevious};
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
    pub argv: Vec<String>,
    pub sandbox: Option<mork_types::sandbox::Sandbox>,
    /// The running build's skills on this host, for a sandbox.
    pub skills: Option<PathBuf>,
    /// The name and address its sandbox's commits carry.
    pub author: (String, String),
    /// The container that a full card's work is done in.
    pub contained: Option<super::container_work::Contained>,
}

impl Engine {
    pub(super) fn worktree(&self, purpose: &Purpose) -> Result<Worktree, String> {
        let c = self.card(purpose.card().ok_or("the work has no card")?)?;
        let project = self.project(&c.project)?;
        let sandbox = self.state.sandboxes.get(&c.id).cloned();
        let (home, skills) = (self.opts.home.clone(), self.ctx.skills.clone());
        let (name, email) = crate::seat_homes::git_user(self.ctx.config.git_author(Some(c.project.as_str())));
        let author = (name.to_owned(), email.to_owned());
        let contained = self.contained(purpose);
        Ok(Worktree { home, card: c, project, argv: self.work_argv(), sandbox, skills, author, contained })
    }
}

impl Worktree {
    pub(super) fn prepare(&self, purpose: &Purpose, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        if let Some(within) = &self.contained {
            return self.plan_contained(within, purpose, exports);
        }
        if mork_core::container::clones::owns(&self.card) {
            return self.plan_apart(purpose, exports);
        }
        match purpose {
            Purpose::Clone { card, at, branch } => self.plan_clone(card, at.as_str(), branch, exports),
            Purpose::Bundle { refresh: None, .. } if let Some(capture) = self.plan_capture(purpose) => capture,
            Purpose::Bundle { card, base_in, recover, refresh, .. } => {
                self.plan_bundle(purpose, card, base_in.as_ref().or(refresh.as_ref()), recover.as_ref(), exports)
            }
            Purpose::Candidate { .. } => self.plan_candidate(purpose, exports),
            Purpose::Sandbox { step, .. } => self.plan_sandbox(purpose, *step, exports),
            _ => Err("the work needs no mirror preparation".into()),
        }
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

    fn plan_clone(&self, card: &CardId, at: &str, branch: &str, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        let c = &self.card;
        let p = &self.project;
        let dir = self.home.clones().join(card.as_str());
        // Reviewers reuse their original proofs to verify a later round's fixes (fac-276).
        if c.mode == Mode::Review {
            super::review_proofs::fresh_review_dir(&self.home, card, &dir)?;
        } else {
            fresh_dir(&dir)?;
        }
        let (bundle, r) = self.bundle_of(&c.project, &format!("{card}-start"), at, exports)?;
        let (into, tip) = self.start_of(at, branch);
        let d = dir.display().to_string();
        let mut pl = plan(
            &Purpose::Clone { card: card.clone(), at: mork_types::Sha::new(at), branch: branch.to_owned() },
            JobKind::Bundle,
            self.argv.clone(),
            &d,
            &c.project,
        )
        .rw(d);
        let base = match tip {
            Some(t) => Some(self.bundle_in(&mut pl, exports, "base", t, format!("refs/remotes/origin/{}", p.base))?),
            None => None,
        };
        let round = c.review.as_deref().and_then(|r| r.open());
        let prev = round.map(|r| self.previous_round(r)).transpose()?.unwrap_or_default();
        let mut bundled = |what: &str, at: &Sha, into: &str| self.bundle_in(&mut pl, exports, what, at, into.into());
        let previous = prev.at.map(|(at, into)| bundled("previous", &at, &into)).transpose()?;
        let extra = prev.extra.iter().map(|(what, at, into)| bundled(what, at, into)).collect::<Result<_, _>>()?;
        if prev.unmerged {
            pl.files.insert(REBASED.into(), UNMERGED.into());
        }
        let order = Order::Clone {
            from: BundleIn { bundle: "{io}/start.bundle".into(), r#ref: r, into: into.clone() },
            branch: branch.to_owned(),
            start: into,
            exclude: p.copy.clone(),
            base,
            local_base: local_base(c, branch, &p.base),
            previous,
            extra,
            rebase_previous: prev.rebase,
        };
        pl.files.insert("work.json".into(), json_of(&order)?);
        pl.copies.insert("start.bundle".into(), bundle);
        Ok(pl)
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

    // Its commits past the fork point, which the clone holds; never past the mirror's tip, which
    // it may not (fac-12). A recovery's fork goes beside the base, so a join's import stays.
    fn plan_bundle(
        &self,
        purpose: &Purpose,
        card: &CardId,
        base_in: Option<&Sha>,
        recover: Option<&Sha>,
        exports: &mut Vec<PathBuf>,
    ) -> Result<Plan, String> {
        let c = &self.card;
        let p = &self.project;
        let dir = self.home.clones().join(card.as_str()).display().to_string();
        let past = self.past(recover)?;
        let mut pl = plan(purpose, JobKind::Bundle, self.argv.clone(), &dir, &c.project).rw(dir);
        let base_in = match base_in {
            Some(tip) => Some(self.bundle_in(&mut pl, exports, "base", tip, self.import_ref(purpose))?),
            None => None,
        };
        let fork_in = match recover {
            Some(fork) => Some(self.bundle_in(&mut pl, exports, "fork", fork, "refs/mork/fork".into())?),
            None => None,
        };
        let local_base = base_in.as_ref().and_then(|_| local_base(c, c.branch.as_deref().unwrap_or_default(), &p.base));
        let base_only = matches!(purpose, Purpose::Bundle { refresh: Some(_), .. });
        let order = Order::Bundle { base_tip: past.0.clone(), base_in, diff: false, fork_in, local_base, base_only };
        pl.files.insert("work.json".into(), json_of(&order)?);
        Ok(pl)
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
        Ok(BundleIn { bundle: format!("{{io}}/{what}.bundle"), r#ref: r, into })
    }

    // An empty folder of its own for the candidate.
    pub(super) fn plan_candidate(&self, purpose: &Purpose, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        let Purpose::Candidate { card, clone, .. } = purpose else {
            return Err("not a candidate".into());
        };
        let dir = self.home.trains().join(format!("{card}-{clone}"));
        fresh_dir(&dir)?;
        let d = dir.display().to_string();
        let mut pl = plan(purpose, JobKind::Bundle, self.argv.clone(), &d, &self.card.project).rw(d);
        let bundled = |what: &str, at: &Sha, into: String| self.bundle_in(&mut pl, exports, what, at, into);
        let order = self.candidate_order(purpose, self.project.copy.clone(), bundled)?;
        pl.files.insert("work.json".into(), json_of(&order)?);
        Ok(pl)
    }

    /// The order for a candidate, with the head, the commit pushed last and `on` each `bundled` from the mirror.
    pub(super) fn candidate_order(
        &self,
        purpose: &Purpose,
        exclude: Vec<String>,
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
            exclude,
        })
    }
}

/// The local branch of the base that a clone gets beside `branch`. A review clone's remote branch is the candidate, not the
/// base (fac-165); no local base there, nor where the card's own branch has the base's name.
pub(super) fn local_base(c: &Card, branch: &str, base: &str) -> Option<String> {
    (c.mode != Mode::Review && branch != base).then(|| base.to_owned())
}
