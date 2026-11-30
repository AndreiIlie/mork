use super::{Engine, Input};
use crate::{clock, store::Store};
use mork_types::routing::Costs;

#[derive(Default)]
pub(super) struct Cache {
    pub costs: Option<Box<Costs>>,
    next_read: i64,
    reading: bool,
}

const REFRESH_MS: i64 = 600_000;

impl Cache {
    pub fn open(store: &Store) -> Result<Self, String> {
        let now = clock::now_ms();
        Ok(Self { costs: Some(read(&store.path, now)?), next_read: now + REFRESH_MS, reading: false })
    }
}

fn read(path: &std::path::Path, now: i64) -> Result<Box<Costs>, String> {
    Store::open_read_only(path).and_then(|s| s.reservation_costs(now)).map(Box::new).map_err(|e| e.to_string())
}

impl Engine {
    pub(super) fn refresh_routing(&mut self, now: i64) {
        if self.routing.reading || now < self.routing.next_read {
            return;
        }
        self.routing.reading = true;
        self.routing.next_read = now + REFRESH_MS;
        let path = self.store.path.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Input::Routing(read(&path, now)));
        });
    }

    pub(super) fn routing_read(&mut self, result: Result<Box<Costs>, String>) {
        self.routing.reading = false;
        match result {
            Ok(costs) => self.routing.costs = Some(costs),
            Err(e) => self.log(&format!("reservation costs: {e}")),
        }
    }
}
