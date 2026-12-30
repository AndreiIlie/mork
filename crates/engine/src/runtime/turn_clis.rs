// What the turns of Codex and Vibe are given beside their prompt, each by its own way of starting.

use super::*;

impl Engine {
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
        shown: &[String],
    ) -> Result<(Vec<String>, mork_types::job::Live), String> {
        let resume = plan.resume.then_some(plan.session.as_deref()).flatten().map(str::to_owned);
        let new_session = if resume.is_some() { None } else { Some(random::uuid().map_err(|e| e.to_string())?) };
        let live = mork_types::job::Live::Vibe {
            session: resume,
            new_session,
            cwd: String::new(),
            images: shown.to_vec(),
            model: seat.model.clone(),
            effort: seat.effort,
            web: seat.web,
            style: self.style(&plan.agent),
        };
        Ok((cli::vibe::argv(), live))
    }

    // Walled, Codex runs its app-server, which messages steer; unwalled, `exec`, which they wait for (fac-389).
    pub(super) fn codex_turn(
        &self,
        plan: &TurnPlan,
        seat: &Seat,
        job_io: &str,
        cwd: &str,
        home: &Path,
        shown: &[String],
    ) -> (Vec<String>, Option<mork_types::job::Live>) {
        let thread = if plan.resume { plan.session.as_deref() } else { None };
        let style = self.style(&plan.agent);
        let agents = home.join(".codex");
        let users = [agents.as_path(), self.ctx.app_codex_home.as_path()];
        let mcp = cli::codex::project_mcp_servers(Path::new(cwd), &users);
        let cap = self.ctx.config.mork.context_cap();
        if self.ctx.wall_of(seat) == WallMode::None {
            return (cli::codex::argv(seat, thread, job_io, &mcp, shown, style.as_deref(), cap), None);
        }
        let (thread, images, model) = (thread.map(str::to_owned), shown.to_vec(), Some(seat.model.clone()));
        let live = mork_types::job::Live::Codex { thread, images, model, effort: Some(seat.effort) };
        (cli::codex::app_server_argv(seat, &mcp, style.as_deref(), cap), Some(live))
    }

    // Its app-server reads the user config `exec` was told to ignore, so the wall shows that config empty.
    pub(super) fn blanked(
        &self,
        id: &JobId,
        live: Option<&mork_types::job::Live>,
        env: &BTreeMap<String, String>,
    ) -> Vec<(String, String)> {
        if !matches!(live, Some(mork_types::job::Live::Codex { .. })) {
            return Vec::new();
        }
        let empty = folder::JobDir::new(self.opts.home.job(id.as_str())).empty().display().to_string();
        let home = env.get("HOME").map(|h| format!("{h}/.codex"));
        let Some(codex) = env.get("CODEX_HOME").cloned().or(home) else { return Vec::new() };
        ["config.toml", "environments.toml"].map(|f| (empty.clone(), format!("{codex}/{f}"))).into()
    }
}
