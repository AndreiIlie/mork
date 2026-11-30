use mork_types::config::view::{ConfigField, ConfigSection, ConfigValue};
use mork_types::config::{Config, Effort, MODEL_CATALOG, PickModel};

fn offers() -> Vec<PickModel> {
    MODEL_CATALOG
        .iter()
        .filter_map(|&(cli, model, label)| {
            let efforts: Vec<_> = cli.efforts(model).iter().copied().filter(|e| Effort::PICKED.contains(e)).collect();
            (!efforts.is_empty()).then(|| PickModel { cli, model: model.into(), label: label.into(), efforts })
        })
        .collect()
}

pub(super) fn section(c: &Config) -> ConfigSection {
    let picks = c.picks.clone().unwrap_or_default();
    let groups = [
        ("researcher", picks.researcher),
        ("reviewer.inside", picks.reviewer.inside),
        ("reviewer.outside", picks.reviewer.outside),
    ];
    let picks = groups
        .into_iter()
        .map(|(key, models)| ConfigField {
            key: key.into(),
            value: Some(ConfigValue::Picks(models)),
            default: Some(ConfigValue::Picks(vec![])),
            offers: offers(),
        })
        .collect();
    ConfigSection { section: "picks".into(), project: None, fields: picks }
}
