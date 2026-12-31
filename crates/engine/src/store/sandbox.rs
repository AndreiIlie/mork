use mork_core::state::State;
use mork_types::sandbox::Sandbox;
pub(super) fn load(s: &mut State, data: &str) -> super::Result<()> {
    let sandbox: Sandbox = serde_json::from_str(data)?;
    s.sandboxes.insert(sandbox.card.clone(), sandbox);
    Ok(())
}
