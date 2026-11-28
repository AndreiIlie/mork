use crate::post::Poster;
use mork_types::{
    CardId, ProjectId,
    card::{Mode, Stage},
    routing::{Axes, FixedRun},
};

pub(crate) fn base(p: &mut Poster<'_>, c: &mut mork_types::card::Card, base: &mork_types::Sha, at: &mork_types::Sha) {
    if c.initial_base.is_none() {
        c.initial_base = Some(base.clone());
        p.journal("card.base", Some(c.id.as_str()), serde_json::json!({"run":c.run,"base":base,"at":at}));
    }
}

pub(super) fn axes(raw: Option<&str>) -> Result<Axes, String> {
    let mut axes = Axes::new();
    let Some(raw) = raw else { return Ok(axes) };
    for pair in raw.split(',') {
        let (topic, value) = pair.split_once('=').ok_or("axes need topic=value pairs")?;
        if topic.is_empty()
            || topic.len() > 32
            || !topic.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(format!("invalid axis topic '{topic}'"));
        }
        let number = value
            .parse::<f64>()
            .ok()
            .filter(|v| (0.0..=1.0).contains(v))
            .and_then(serde_json::Number::from_f64)
            .ok_or("axis value must be in 0..=1")?;
        if axes.insert(topic.to_owned(), number).is_some() {
            return Err(format!("duplicate axis '{topic}'"));
        }
        if axes.len() > 12 {
            return Err("at most 12 axes are accepted".into());
        }
    }
    Ok(axes)
}

pub(super) fn fixed(p: &Poster<'_>, id: &CardId, project: &ProjectId) -> Result<FixedRun, String> {
    let target = p
        .card(id)
        .filter(|c| &c.project == project && c.mode == Mode::Full && c.stage == Stage::Done)
        .ok_or_else(|| format!("{id} must be a landed full card of {project}"))?;
    Ok(FixedRun { card: id.clone(), run: target.run })
}
