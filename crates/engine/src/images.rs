//! Local Docker agent image builds from standalone trusted recipes.

use std::path::Path;

use crate::jobs::docker::{self, BuiltImage};

pub mod dockerfile;
pub mod recipe;
pub mod stage;

/// Loads a recipe, verifies the local Docker daemon and builder, stages a private context and builds.
pub fn build(recipe_path: &Path) -> Result<BuiltImage, String> {
    let (recipe, recipe_dir) = recipe::load(recipe_path)?;
    let target = docker::check_local_daemon()?;
    let staged = stage::stage(&recipe, &recipe_dir)?;
    docker::build_and_tag(target, staged.context_dir(), staged.metadata_file(), staged.iid_file(), &recipe.project)
}
