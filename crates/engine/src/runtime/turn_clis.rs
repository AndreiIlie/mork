// What a Vibe turn needs: the account whose subscription Mork checked, and its live start.

use super::*;
use crate::random;

impl Engine {
    /// Refuses to start a Vibe job, a recovered or retried one included, while its pool isn't known to be paid for.
    pub(super) fn vibe_ready(&self, job: &Job) -> Result<(), String> {
        match job.spec.live {
            Some(mork_types::job::Live::Vibe { .. }) => self.verified_vibe_identity().map(|_| ()),
            _ => Ok(()),
        }
    }

    pub(super) fn verified_vibe_identity(&self) -> Result<mork_types::usage::VibeIdentity, String> {
        let st = &self.views_cache.vibe_status;
        if st.auth != mork_types::usage::VibeAuth::Ready {
            return Err(format!("vibe pool is not ready for launch ({:?})", st.auth));
        }
        st.identity
            .clone()
            .filter(mork_types::usage::VibeIdentity::is_valid)
            .ok_or_else(|| "vibe pool has no verified account identity".to_owned())
    }

    /// Refuses a login of another `account` than the one whose Pro and PAYG Mork checked: no Vibe turn begins on it.
    pub(in crate::runtime) fn billed(&self, account: Option<&str>) -> Result<(), String> {
        let verified = self.verified_vibe_identity()?.key();
        let same = account.is_none_or(|a| a == verified);
        same.then_some(()).ok_or_else(|| "Vibe's login changed since its subscription was checked".into())
    }

    pub(in crate::runtime) fn vibe_turn(
        &self,
        plan: &TurnPlan,
        seat: &Seat,
    ) -> Result<(Vec<String>, mork_types::job::Live), String> {
        let resume = plan.resume.then_some(plan.session.as_deref()).flatten().map(str::to_owned);
        let new_session = if resume.is_some() { None } else { Some(random::uuid().map_err(|e| e.to_string())?) };
        let live = mork_types::job::Live::Vibe {
            session: resume,
            new_session,
            cwd: String::new(),
            images: Vec::new(),
            model: seat.model.clone(),
            effort: seat.effort,
            web: seat.web,
            style: self.style(&plan.agent),
        };
        Ok((cli::vibe::argv(), live))
    }
}
