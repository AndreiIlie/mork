use super::Command;

impl Command {
    /// The command's name, as the catalog has it.
    pub fn name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_object().and_then(|o| o.keys().next().cloned()))
            .unwrap_or_default()
    }

    /// Parses a command, strictly: the catalog's check first, so every refusal names its field, then the type.
    pub fn parse(v: &serde_json::Value, faults: bool) -> Result<Self, crate::catalog::Invalid> {
        crate::catalog::validate(v, faults)?;
        serde_json::from_value(v.clone())
            .map_err(|e| crate::catalog::Invalid { field: "cmd".into(), message: e.to_string() })
    }

    /// The command's declaration in the catalog: its fields, the area that decides it, whether it is a read.
    pub fn spec(&self) -> Option<&'static crate::catalog::CommandSpec> {
        crate::catalog::find(&self.name(), true)
    }

    /// Whether the command acts outward, so a reload under way refuses it (1.8.6.2).
    pub fn acts_outward(&self) -> bool {
        !self.spec().is_some_and(|s| s.read)
    }
}
