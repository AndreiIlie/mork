//! A whiteboard (fac-964): the layers a card or a deliverable touches, each with its nodes and the arrows between them.
//! It holds no positions: the window lays it out from the order of its layers and of each layer's nodes.

use serde::{Deserialize, Serialize};

/// A drawing of layers in top-down stack order (UI through Third party, other lanes in write order between
/// Concurrency and Third party); empty means no board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whiteboard {
    pub layers: Vec<Layer>,
}

const LAYER_RANKS: &[(&str, u8)] = &[
    ("UI", 0),
    ("UI controller", 1),
    ("Route / Network", 2),
    ("Validation", 3),
    ("Service", 4),
    ("Concurrency", 5),
    ("Third party", 7),
];

fn layer_rank(name: &str) -> u8 {
    LAYER_RANKS.iter().find(|(known, _)| name.eq_ignore_ascii_case(known)).map_or(6, |(_, rank)| *rank)
}

/// One lane of a whiteboard: its name and its nodes in the order they were written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub nodes: Vec<Node>,
}

/// One box of a layer, its name unique on its whiteboard.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The names of the nodes its arrows point to; one naming no node is kept and drawn once that node exists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Where a click on it leads instead of its details, `http://` or `https://` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Whiteboard {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// A copy whose layers are in top-down stack order, other lanes keeping their write order between Concurrency and
    /// Third party.
    pub fn ordered(&self) -> Self {
        let mut layers = self.layers.clone();
        layers.sort_by_key(|l| layer_rank(&l.name));
        Self { layers }
    }

    /// Its plan text: a heading per layer in top-down stack order, under it one per node with its text, arrows and URL.
    pub fn words(&self) -> String {
        let ordered = self.ordered();
        let mut blocks = Vec::new();
        for layer in &ordered.layers {
            blocks.push(format!("### {}", layer.name));
            for node in &layer.nodes {
                blocks.push(format!("#### {}", node.name));
                if !node.text.trim().is_empty() {
                    blocks.push(node.text.trim().to_owned());
                }
                if !node.links.is_empty() {
                    blocks.push(format!("Arrows to: {}", node.links.join(", ")));
                }
                if let Some(url) = &node.url {
                    blocks.push(format!("Opens: {url}"));
                }
            }
        }
        blocks.join("\n\n")
    }

    /// Writes one node whole (in place or last in its layer), keeping layers in top-down stack order.
    /// Names are trimmed and compared exactly; unknown lanes keep write order between Concurrency and Third party.
    pub fn write(&mut self, layer: &str, node: Node) -> Result<(), String> {
        let layer = layer.trim();
        let node = Node {
            name: node.name.trim().to_owned(),
            text: node.text,
            links: node.links.iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect(),
            url: node.url.map(|u| u.trim().to_owned()),
        };
        if layer.is_empty() || node.name.is_empty() {
            return Err("a node needs a layer and a name, neither empty".into());
        }
        if let Some(url) = node.url.as_ref().filter(|u| !u.starts_with("http://") && !u.starts_with("https://")) {
            return Err(format!("`{url}` is no link a node opens: a URL starts with http:// or https://"));
        }
        let holds = |l: &&Layer| l.name != layer && l.nodes.iter().any(|n| n.name == node.name);
        if let Some(other) = self.layers.iter().find(holds) {
            return Err(format!(
                "the layer \"{}\" already holds a node \"{}\": a node's name is unique on its board",
                other.name, node.name
            ));
        }
        let at = self.layers.iter().position(|l| l.name == layer).unwrap_or(self.layers.len());
        if at == self.layers.len() {
            self.layers.push(Layer { name: layer.to_owned(), nodes: Vec::new() });
        }
        let nodes = &mut self.layers[at].nodes;
        match nodes.iter_mut().find(|n| n.name == node.name) {
            Some(old) => *old = node,
            None => nodes.push(node),
        }
        self.layers.sort_by_key(|l| layer_rank(&l.name));
        Ok(())
    }

    /// Removes `layer`'s node, or the layer with its nodes when none is named; the refusal's words when it isn't there.
    pub fn delete(&mut self, layer: &str, node: Option<&str>) -> Result<(), String> {
        let layer = layer.trim();
        let Some(at) = self.layers.iter().position(|l| l.name == layer) else {
            return Err(format!("the board has no layer \"{layer}\""));
        };
        let Some(node) = node.map(str::trim) else {
            self.layers.remove(at);
            return Ok(());
        };
        let nodes = &mut self.layers[at].nodes;
        let Some(i) = nodes.iter().position(|n| n.name == node) else {
            return Err(format!("the layer \"{layer}\" has no node \"{node}\""));
        };
        nodes.remove(i);
        Ok(())
    }
}
