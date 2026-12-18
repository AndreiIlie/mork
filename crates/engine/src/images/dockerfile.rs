//! Deterministic Dockerfile rendering with project dependencies cached below agent CLI layers.

use std::fmt::Write as _;

use super::recipe::Recipe;

/// Renders the Dockerfile for a validated recipe with no `ARG`s and no host paths.
pub fn render(recipe: &Recipe) -> String {
    let mut out = String::new();
    let work_dir = format!("/work/{}", recipe.project);
    let deps_path = format!("{work_dir}/{}", recipe.deps_dir);

    let _ = writeln!(out, "FROM {}", recipe.base_image);
    let project_lines = normalize_dockerfile_block(&recipe.project_dockerfile);
    if !project_lines.is_empty() {
        out.push_str(&project_lines);
        out.push('\n');
    }
    let _ = writeln!(out, "WORKDIR {work_dir}");
    let _ = writeln!(out, "{}", copy_instruction("inputs/", &format!("{work_dir}/")));
    let _ = writeln!(out, "RUN ( {} ) && test -d {}", recipe.deps_command.trim(), shell_quote(&deps_path));

    for (name, payload) in recipe.clis.entries() {
        let _ =
            writeln!(out, "{}", copy_instruction(&format!("clis/{name}/binary"), &format!("/usr/local/bin/{name}")));
        for (idx, comp) in payload.companions.iter().enumerate() {
            let _ = writeln!(out, "{}", copy_instruction(&format!("clis/{name}/companions/{idx}"), &comp.dest));
        }
    }
    out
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

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
