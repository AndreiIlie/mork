// Projects stay visible before their first look-back and while a report is paused or still starting.

use mork_types::lookback::{LastView, ProjectView, Read, ReadView, Trigger};

use crate::decide::Ctx;
use crate::lifecycle::trigger;
use crate::state::State;

use super::outside::Outside;

pub(super) fn projects(state: &State, outside: &Outside, ctx: Ctx<'_>) -> Vec<ProjectView> {
    ctx.config
        .ordered_projects()
        .map(|project| project_view(state, project, outside, ctx))
        .collect()
}

fn project_view(state: &State, project: &mork_types::ProjectId, outside: &Outside, ctx: Ctx<'_>) -> ProjectView {
    let live = crate::lifecycle::lookback::live(state, project);
    let completed = state.lookbacks.get(project);
    let offer = std::cell::OnceCell::new();
    let rows = Read::ALL
        .into_iter()
        .map(|read| {
            let last = completed.and_then(|reads| reads.get(&read)).map(|c| {
                let commits = outside
                    .lookback_counts
                    .get(&(project.clone(), read))
                    .filter(|(commit, _)| c.commit.as_ref() == Some(commit))
                    .map(|(_, count)| *count);
                last_view(c.ended_ms, outside.tz_offset_min, commits)
            });
            let running = live.filter(|(_, active)| *active == read).map(|(id, _)| id.clone());
            let mode = ctx.config.projects[project].passes.get(&read).map(|p| p.mode).unwrap_or_default();
            let auto = (mode == Trigger::Auto && running.is_none()).then(|| {
                let check = offer.get_or_init(|| trigger::starting_check(state, project, ctx));
                trigger::auto_view(state, project, read, check, ctx)
            });
            ReadView { read, last, running, mode, auto }
        })
        .collect();
    ProjectView { project: project.clone(), rows }
}

fn last_view(ended_ms: i64, offset_min: i32, commits: Option<u32>) -> LastView {
    let local = ended_ms.saturating_add(i64::from(offset_min) * 60_000);
    let (y, mo, d, h, mi, _) = crate::state::names::civil_from_ms(local);
    LastView { date: format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}"), ended_ms, commits }
}
