use mork_types::{
    config::{Cli, Effort, bench},
    routing::{Arm, Fit, NEUTRAL_HARDNESS, Term},
};
use std::collections::BTreeMap;

pub(super) fn sigmoid(z: f64) -> f64 {
    1.0 / (1.0 + (-z).exp())
}

fn prior(key: &str) -> (f64, f64) {
    if key == "hardness" {
        (bench::HARDNESS, 1.0)
    } else if key.starts_with("arm:") || key.starts_with("judge:") {
        (0.0, bench::ARM_PRECISION)
    } else {
        (0.0, bench::FAMILY_PRECISION)
    }
}

pub(super) fn term(fit: Option<&Fit>, key: &str) -> Term {
    let (mean, precision) = prior(key);
    fit.and_then(|f| f.terms.get(key)).copied().unwrap_or(Term { mean, sd: precision.sqrt().recip(), rows: 0.0 })
}

pub(super) fn arm_key(a: &Arm) -> String {
    format!("{}:{}:{}", a.cli.as_str(), a.model, a.effort.as_str())
}

pub(super) fn arms(fit: &Fit) -> impl Iterator<Item = Arm> {
    fit.terms.keys().filter_map(|key| {
        let (cli, rest) = key.strip_prefix("arm:")?.split_once(':')?;
        let (model, effort) = rest.rsplit_once(':')?;
        Some(Arm { cli: Cli::parse(cli)?, model: model.into(), effort: Effort::parse(effort)? })
    })
}

pub(super) fn offset(index: f64) -> f64 {
    0.036 * (index - 55.0)
}

pub(super) struct Prediction {
    pub mean: f64,
    pub draw: f64,
    pub upper: f64,
    pub neutral: f64,
}

pub(super) fn predict(
    fit: Option<&Fit>,
    a: &Arm,
    index: f64,
    req: &super::choose::Request<'_>,
    suite: f64,
    seed: &str,
) -> Prediction {
    let family = format!("family:{}", a.model);
    let arm = format!("arm:{}", arm_key(a));
    let f = term(fit, &family);
    let t = term(fit, &arm);
    let z0 = offset(index)
        + term(fit, "base").mean
        + f.mean
        + t.mean
        + term(fit, &format!("project:{}", req.leaf.unwrap_or_default())).mean
        + fit.map_or(0.0, |v| v.typical_judges);
    let z = z0 + term(fit, "hardness").mean * (req.hardness - NEUTRAL_HARDNESS);
    let draw = |k: &str| super::sample::Draw::new(&format!("{seed}:{k}")).normal();
    let logit = |z: f64| {
        let p = (sigmoid(z) * suite).clamp(f64::MIN_POSITIVE, 1.0 - f64::EPSILON);
        p.ln() - (-p).ln_1p()
    };
    Prediction {
        mean: sigmoid(z) * suite,
        draw: sigmoid(z + draw(&family) * f.sd + draw(&arm) * t.sd) * suite,
        upper: logit(z0 + 1.28 * f.sd.hypot(t.sd)),
        neutral: logit(z0),
    }
}

pub(super) fn margin(fit: Option<&Fit>, h: f64) -> f64 {
    let base = term(fit, "base").mean;
    let w = term(fit, "hardness").mean;
    bench::GATE_MARGIN * sigmoid(-base) / sigmoid(-base - w * (h - NEUTRAL_HARDNESS))
}

pub(super) struct Row {
    terms: BTreeMap<String, f64>,
    offset: f64,
    y: f64,
    weight: f64,
}

impl Row {
    pub(super) fn new(a: &Arm, project: &str, h: f64, judges: &[Arm], y: f64, weight: f64) -> Self {
        let mut terms = BTreeMap::from([
            ("base".into(), 1.0),
            (format!("family:{}", a.model), 1.0),
            (format!("arm:{}", arm_key(a)), 1.0),
            (format!("project:{project}"), 1.0),
            ("hardness".into(), h - NEUTRAL_HARDNESS),
        ]);
        for j in judges {
            *terms.entry(format!("judge:{}", arm_key(j))).or_default() += 1.0;
        }
        let index = bench::benchmark(&a.model, a.effort).map_or(55.0, |v| v.0);
        Self { terms, offset: offset(index), y, weight }
    }
}

struct Column {
    mean: f64,
    precision: f64,
    prior: f64,
    sd: f64,
    entries: Vec<(usize, f64)>,
}

impl Column {
    fn update(&mut self, rows: &[Row], logits: &mut [f64], hardness: bool) -> f64 {
        let mut gradient = (self.prior - self.mean) * self.precision;
        let mut curvature = self.precision;
        for &(i, x) in &self.entries {
            let p = sigmoid(logits[i]);
            gradient += rows[i].weight * (rows[i].y - p) * x;
            curvature += rows[i].weight * p * (1.0 - p) * x * x;
        }
        self.sd = curvature.sqrt().recip();
        let mut next = self.mean + (gradient / curvature).clamp(-1.0, 1.0);
        if hardness {
            next = next.clamp(-8.0, -1.0);
        }
        let step = next - self.mean;
        self.mean = next;
        for &(i, x) in &self.entries {
            logits[i] += step * x;
        }
        step.abs()
    }
}

pub(super) fn learn(rows: &[Row]) -> Fit {
    let mut cols = BTreeMap::new();
    let mut logits = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut z = row.offset;
        for (key, &x) in &row.terms {
            let (prior, precision) = prior(key);
            let col = cols.entry(key).or_insert_with(|| Column {
                mean: prior,
                precision,
                prior,
                sd: 0.0,
                entries: Vec::new(),
            });
            col.entries.push((i, x));
            z += prior * x;
        }
        logits.push(z);
    }
    for _ in 0..30 {
        let mut max: f64 = 0.0;
        for (k, c) in &mut cols {
            max = max.max(c.update(rows, &mut logits, k.as_str() == "hardness"));
        }
        if max < 1e-6 {
            break;
        }
    }
    let mut fit = Fit::default();
    let weight = rows.iter().map(|r| r.weight).sum::<f64>();
    for (key, col) in cols {
        if key.starts_with("judge:") && weight > 0.0 {
            fit.typical_judges += col.mean * col.entries.iter().map(|&(i, x)| x * rows[i].weight).sum::<f64>() / weight;
        }
        fit.terms.insert(
            key.clone(),
            Term { mean: col.mean, sd: col.sd, rows: col.entries.iter().map(|&(i, _)| rows[i].weight).sum() },
        );
    }
    fit
}
