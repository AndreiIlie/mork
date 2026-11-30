use super::{CLAMP, PAR, PRIOR};
use mork_types::config::bench;
use mork_types::routing::{Arm, Estimate, Metric, Statistics};
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
pub(super) struct Posterior {
    pub mean: f64,
    pub weight: f64,
}

impl Posterior {
    pub fn variance(self) -> f64 {
        self.mean * (1.0 - self.mean) / (self.weight + 1.0)
    }

    pub fn observed_weight(self) -> f64 {
        self.weight - PRIOR
    }
}

fn shrink(prior: f64, counts: Estimate) -> Posterior {
    let weight = counts.weight + PRIOR;
    Posterior { mean: (prior * PRIOR + counts.sum) / weight, weight }
}

pub(super) struct Population<'a> {
    pub stats: &'a Statistics,
    pub role: &'a str,
    pub mean_index: f64,
}

impl Population<'_> {
    pub fn levels(&self, metric: Metric, a: &Arm, leaf: Option<&str>) -> [Posterior; 2] {
        let arms = self.stats.outcomes.get(&(self.role.to_owned(), metric));
        let mut population = Estimate::default();
        let mut benchmark = Estimate::default();
        for (arm, data) in arms.into_iter().flatten() {
            let Some(index) = bench::benchmark(&arm.model, arm.effort) else { continue };
            benchmark.add(index * data.global.weight, data.global.weight);
            population.add(data.global.sum, data.global.weight);
        }
        let index = bench::benchmark(&a.model, a.effort).unwrap_or_default();
        let prior = population.mean(PAR) * index / benchmark.mean(self.mean_index);
        let data = arms.and_then(|group| group.get(a));
        let estimate = |prior: f64, counts| shrink(prior.clamp(CLAMP.0, CLAMP.1), counts);
        let global = estimate(prior, data.map(|l| l.global).unwrap_or_default());
        let counts = data.and_then(|l| l.leaves.get(leaf?)).copied().unwrap_or_default();
        let local = if leaf.is_some() { estimate(global.mean, counts) } else { global };
        [global, local]
    }
}
