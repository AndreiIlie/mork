//! Deterministic Dockerfile rendering with project dependencies cached below agent CLI layers.

use std::fmt::Write as _;

use super::recipe::{Clis, Recipe, VIBE_DIR, VIBE_PROGRAM};
use crate::jobs::door_ssh;

/// Renders the Dockerfile for a validated recipe with no `ARG`s and no host paths.
pub fn render(recipe: &Recipe) -> String {
    let mut out = String::new();
    let work_dir = format!("/work/{}", recipe.project);
    let deps_path = format!("{work_dir}/{}", recipe.deps_dir);

    let vibe = recipe.clis.vibe.as_ref().and_then(|v| v.version.as_deref());

    let stage = if vibe.is_some() { " AS mork-base" } else { "" };
    let _ = writeln!(out, "FROM {}{stage}", recipe.base_image);
    let project_lines = normalize_dockerfile_block(&recipe.project_dockerfile);
    if !project_lines.is_empty() {
        out.push_str(&project_lines);
        out.push('\n');
    }
    if let Some(version) = vibe {
        out.push_str(&vibe_stage(version));
        out.push_str("FROM mork-base\n");
    }
    let _ = writeln!(out, "WORKDIR {work_dir}");
    out.push_str(
        "RUN --mount=type=bind,source=inputs,target=/mnt/mork-inputs,readonly \
         umask 022 && cp -R --remove-destination /mnt/mork-inputs/. .\n",
    );
    let _ = writeln!(out, "RUN ( {} ) && test -d {}", recipe.deps_command.trim(), door_ssh::quoted(&deps_path));

    for (name, payload) in recipe.clis.entries() {
        let _ = writeln!(out, "{}", copy_instruction(&format!("clis/{name}/binary"), &Clis::binary_dest(name)));
        for (idx, comp) in payload.companions.iter().enumerate() {
            let _ = writeln!(out, "{}", copy_instruction(&format!("clis/{name}/companions/{idx}"), &comp.dest));
        }
    }
    if vibe.is_some() {
        out.push_str(&vibe_layers());
    }
    out
}

// A stage of its own installs as root whatever the image's user, and sees none of the project's files.
fn vibe_stage(version: &str) -> String {
    format!(
        "FROM mork-base AS mork-vibe\n\
         USER root\n\
         RUN cd / \
         && uv venv --no-config --no-python-downloads --python '>=3.12' {VIBE_DIR} \
         && uv pip install --no-config --no-cache --compile-bytecode --python {VIBE_DIR}/bin/python \
         mistral-vibe=={version}\n"
    )
}

// The last line starts the program as the image's user, in a home that leaves nothing in the image.
fn vibe_layers() -> String {
    format!(
        "COPY --from=mork-vibe [\"{VIBE_DIR}\", \"{VIBE_DIR}\"]\n\
         COPY --from=mork-vibe [\"{VIBE_DIR}/bin/vibe-app-server\", \"{VIBE_PROGRAM}\"]\n\
         RUN cd / && home=\"$(mktemp -d)\" \
         && HOME=\"$home\" VIBE_HOME=\"$home/.vibe\" vibe-app-server --disable-external-monitoring < /dev/null \
         && rm -rf \"$home\"\n"
    )
}

/// Normalizes line endings and surrounding blank lines in `project_dockerfile`.
pub(crate) fn normalize_dockerfile_block(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

fn copy_instruction(src: &str, dst: &str) -> String {
    let src_json = serde_json::to_string(src).unwrap_or_else(|_| format!("\"{src}\""));
    let dst_json = serde_json::to_string(dst).unwrap_or_else(|_| format!("\"{dst}\""));
    format!("COPY [{src_json}, {dst_json}]")
}
