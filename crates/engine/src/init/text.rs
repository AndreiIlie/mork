use std::path::Path;

pub(super) use mork_types::target::valid_prefix;
use serde::Serialize;

use super::detect::Tools;

fn quote(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

fn path_text(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| format!("path is not valid UTF-8: {}", p.display()))
}

pub(super) fn global(tools: &Tools, bin_tools: &Path, assets: Option<&Path>, author: &str) -> Result<String, String> {
    let mut out = "[mork]\nweb_port = 41900\n".to_owned();
    if !tools.links.is_empty() {
        out.push_str(&format!("toolchains = [{{ path = {}, bin = \"bin\" }}]\n", quote(path_text(bin_tools)?)));
    }
    if let Some(assets) = assets {
        out.push_str(&format!("web_assets = {}\n", quote(path_text(assets)?)));
    }
    out.push_str(&format!("\n[git]\nauthor = {}\n", quote(author)));
    Ok(out)
}

pub(super) fn name(root: &Path, given: Option<&str>) -> Result<String, String> {
    let name = given.or_else(|| root.file_name()?.to_str()).unwrap_or("");
    if mork_types::target::valid_project_name(name) {
        Ok(name.into())
    } else {
        Err("pass --name with a project name using letters, digits, dots, underscores or dashes".into())
    }
}

pub(super) fn prefix(name: &str, given: Option<&str>) -> Result<String, String> {
    let derived: String =
        name.chars().filter(char::is_ascii_alphabetic).take(3).map(|c| c.to_ascii_lowercase()).collect();
    let prefix = given.unwrap_or(&derived);
    if valid_prefix(prefix) { Ok(prefix.into()) } else { Err("pass --prefix with one or more ASCII letters".into()) }
}

pub(super) fn test_command<'a>(given: Option<&'a str>, cargo: bool, package: Option<&str>) -> Result<&'a str, String> {
    let npm = || {
        let json: serde_json::Value = serde_json::from_str(package?).ok()?;
        json["scripts"]["test"].as_str().filter(|s| !s.trim().is_empty()).map(|_| "npm test")
    };
    given
        .or_else(|| cargo.then_some("cargo test"))
        .or_else(npm)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "no test command found: pass --test '<command>'".into())
}

#[derive(Serialize)]
pub(super) struct Project<'a> {
    pub repo: &'a Path,
    pub base: &'a str,
    pub test: &'a str,
    pub install: Option<&'static str>,
}

pub(super) fn add_project(
    old: &str,
    name: &str,
    board: &Path,
    project: &Project<'_>,
    image: &str,
) -> Result<String, String> {
    let mut out = old.to_owned();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!(
        "\n[projects.{}]\nboard = {{ kind = \"markdown\", path = {} }}\n",
        quote(name),
        quote(path_text(board)?)
    ));
    out.push_str(&toml::to_string(project).map_err(|e| e.to_string())?);
    out.push_str(&format!("\n[projects.{}.container]\nimage = {}\n", quote(name), quote(image)));
    Ok(out)
}

pub(super) fn board(name: &str, prefix: &str) -> String {
    format!("project_name: \"{name}\"\ntask_prefix: \"{prefix}\"\nstatuses: [\"Backlog\", \"In Progress\", \"Done\"]\n")
}

pub(super) fn destinations_outside(repo: &Path, destinations: &[&Path]) -> Result<(), String> {
    if let Some(path) = destinations.iter().find(|p| p.starts_with(repo)) {
        return Err(format!("{} would be written inside the repository", path.display()));
    }
    Ok(())
}
