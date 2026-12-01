use crate::post::Poster;
use mork_types::{
    CardId, ProjectId,
    card::{Mode, Stage},
    routing::FixedRun,
};

pub(crate) fn base(p: &mut Poster<'_>, c: &mut mork_types::card::Card, base: &mork_types::Sha, at: &mork_types::Sha) {
    if c.initial_base.is_none() {
        c.initial_base = Some(base.clone());
        c.initial_head = Some(at.clone());
        p.journal("card.base", Some(c.id.as_str()), serde_json::json!({"run":c.run,"base":base,"at":at}));
    }
}

pub(super) fn fixed(p: &Poster<'_>, id: &CardId, project: &ProjectId) -> Result<FixedRun, String> {
    let target = p
        .card(id)
        .filter(|c| &c.project == project && c.mode == Mode::Full && c.stage == Stage::Done)
        .ok_or_else(|| format!("{id} must be a landed full card of {project}"))?;
    Ok(FixedRun { card: id.clone(), run: target.run })
}
