//! Local project registration, before an engine or its data folders need to exist.

mod detect;
mod text;

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use mork_types::config::{BoardConfig, Config};

use crate::paths::Home;
use crate::{config, container_config, files, git, seat_homes};

#[derive(Default)]
pub struct Options<'a> {
    pub repo: Option<&'a str>,
    pub name: Option<&'a str>,
    pub prefix: Option<&'a str>,
    pub test: Option<&'a str>,
    pub image: Option<&'a str>,
}

fn at(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn optional<T>(result: io::Result<T>, path: &Path) -> Result<Option<T>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(at(path, e)),
    }
}

fn resolved(path: &Path) -> Result<PathBuf, String> {
    if let Some(real) = optional(path.canonicalize(), path)? {
        return Ok(real);
    }
    if optional(fs::symlink_metadata(path), path)?.is_some() {
        return Err(at(path, "dangling link"));
    }
    let abs = std::path::absolute(path).map_err(|e| at(path, e))?;
    let parent = abs.parent().ok_or_else(|| at(path, "missing parent"))?;
    let name = abs.file_name().ok_or_else(|| at(path, "unresolved path"))?;
    Ok(resolved(parent)?.join(name))
}

struct Existing {
    text: String,
    config: Config,
}

impl Existing {
    fn read(path: &Path) -> Result<Option<Self>, String> {
        let Some(text) = optional(fs::read_to_string(path), path)? else { return Ok(None) };
        let config = config::parse(&text).map_err(|e| at(path, e))?;
        Ok(Some(Self { text, config }))
    }

    fn registered(&self, repo: &Path) -> Option<String> {
        self.config
            .projects
            .iter()
            .find(|(_, p)| Path::new(&p.repo).canonicalize().is_ok_and(|path| path == repo))
            .map(|(name, _)| format!("{} is already registered as {name}", repo.display()))
    }

    fn check_prefix(&self, prefix: &str) -> Result<(), String> {
        for (name, project) in &self.config.projects {
            let BoardConfig::Markdown { path } = &project.board;
            let path = Path::new(path).join("backlog/config.yml");
            if let Some(contents) = optional(fs::read_to_string(&path), &path)? {
                let (used, _) = mork_core::board::config(&contents).map_err(|e| at(&path, e))?;
                if prefix.eq_ignore_ascii_case(&used) {
                    return Err(format!("prefix {prefix} belongs to {name}: pass --prefix with unused letters"));
                }
            }
        }
        Ok(())
    }
}

struct Setup {
    tools: detect::Tools,
    assets: Option<PathBuf>,
    bundled: bool,
    author: String,
}

impl Setup {
    fn detect(repo: &Path, bin: &Path) -> Result<Self, String> {
        let tools = detect::installed()?;
        let identity = |key| {
            git::unlogged(repo, &["config", "--get", key])
                .ok()
                .filter(|s| !s.trim().is_empty())
                .ok_or("set git config user.name and git config user.email before running init")
        };
        let author = format!("{} <{}>", identity("user.name")?, identity("user.email")?);
        // Pages beside the binary need no setting: the bridge serves each build's own, which a set path would pin.
        let bundled = crate::web::resolve_assets(bin, None).is_some();
        let assets = if bundled { None } else { detect::web_assets(bin) };
        Ok(Self { tools, assets, bundled, author })
    }

    fn check_links(&self, tools: &Path) -> Result<(), String> {
        for (name, target) in &self.tools.links {
            let link = tools.join("bin").join(name);
            if optional(fs::symlink_metadata(&link), &link)?.is_some()
                && !fs::read_link(&link).is_ok_and(|path| path == *target)
            {
                return Err(at(&link, "already exists with a different target"));
            }
        }
        Ok(())
    }

    fn links(&self, home: &Home) -> Result<(), String> {
        if !self.tools.links.is_empty() {
            let rel = Path::new("tools/bin");
            seat_homes::mkdir(home.root(), rel).map_err(|e| at(&home.tools(), e))?;
            for (name, target) in &self.tools.links {
                mork_sys::link_beneath(home.root(), &rel.join(name), target)
                    .map_err(|e| at(&home.tools().join("bin").join(name), e))?;
            }
        }
        Ok(())
    }
}

fn board_prefix(home: &Home, file: &Path, name: &str, given: Option<&str>) -> Result<(String, bool), String> {
    let path = home.root().join(file);
    let Some(mut f) = optional(mork_sys::open_beneath(home.root(), file), &path)? else {
        return Ok((text::prefix(name, given)?, true));
    };
    let mut content = String::new();
    f.read_to_string(&mut content).map_err(|e| at(&path, e))?;
    let (prefix, _) = mork_core::board::config(&content).map_err(|e| at(&path, e))?;
    if !text::valid_prefix(&prefix) {
        return Err(at(&path, "task_prefix must contain only ASCII letters"));
    }
    if given.is_some_and(|s| !s.eq_ignore_ascii_case(&prefix)) {
        return Err(at(&path, format!("task_prefix is {prefix}, different from --prefix")));
    }
    Ok((prefix, false))
}

fn write_board(home: &Home, backlog: &Path, name: &str, prefix: &str, new: bool) -> Result<(), String> {
    for dir in ["tasks", "completed", "archive/tasks"] {
        let rel = backlog.join(dir);
        seat_homes::mkdir(home.root(), &rel).map_err(|e| at(&home.root().join(rel), e))?;
    }
    if new {
        let file = backlog.join("config.yml");
        mork_sys::write_beneath(home.root(), &file, text::board(name, prefix).as_bytes())
            .map_err(|e| at(&home.root().join(file), e))?;
    }
    Ok(())
}

fn directory(path: &Path) -> Result<File, String> {
    fs::create_dir_all(path).and_then(|()| File::open(path)).map_err(|e| at(path, e))
}

pub(crate) struct DirectoryLock(File);

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        // A copy of the descriptor can outlive the edit and keep its flock after close.
        let _ = self.0.unlock();
    }
}

pub(crate) fn lock(file: File) -> Result<DirectoryLock, String> {
    if mork_sys::try_lock_exclusive(&file).map_err(|e| e.to_string())? {
        Ok(DirectoryLock(file))
    } else {
        Err("another mork init is running".into())
    }
}

fn locks(home: &Path, config: &Path) -> Result<(DirectoryLock, Option<DirectoryLock>), String> {
    let home = lock(directory(home)?)?;
    let parent = directory(config.parent().ok_or("config path has no parent")?)?;
    let id = |f: &File| f.metadata().map(|m| (m.dev(), m.ino())).map_err(|e| e.to_string());
    let distinct = id(&parent)? != id(&home.0)?;
    let parent = if distinct { Some(lock(parent)?) } else { None };
    Ok((home, parent))
}

fn command(program: &str) -> String {
    if program.is_empty() {
        return "mork".into();
    }
    if program.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/' | b'_' | b'-')) {
        program.to_owned()
    } else {
        crate::jobs::door_ssh::quoted(program)
    }
}

struct Registration {
    home: Home,
    config: PathBuf,
    root: PathBuf,
    name: String,
    base: String,
    test: String,
    image: String,
    install: Option<&'static str>,
}

fn checked_image(given: Option<&str>) -> Result<String, String> {
    let Some(image) = given else {
        return Err(
            "pass --image <image> naming a local Docker image (init never pulls or checks Docker; build one with \
             mork image build <recipe>)"
                .into(),
        );
    };
    if !container_config::valid_image(image) {
        return Err(
            "pass --image <image> with a non-empty local Docker image name, no leading dash and no whitespace \
             (init never pulls or checks Docker)"
                .into(),
        );
    }
    Ok(image.to_owned())
}

impl Registration {
    fn prepare(home: Home, config: PathBuf, root: PathBuf, opts: &Options<'_>) -> Result<Self, String> {
        let image = checked_image(opts.image)?;
        let branch = git::unlogged(&root, &["symbolic-ref", "--quiet", "HEAD"])
            .map_err(|_| "check out a branch: HEAD is detached")?;
        let base = branch.strip_prefix("refs/heads/").ok_or("HEAD does not name a branch")?.to_owned();
        git::unlogged(&root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .map_err(|_| "the branch needs a commit")?;
        let name = text::name(&root, opts.name)?;
        if opts.prefix.is_some_and(|s| !text::valid_prefix(s)) {
            return Err("pass --prefix with one or more ASCII letters".into());
        }
        let board = home.boards().join(&name).join("backlog");
        for destination in [
            config.clone(),
            home.tools().join("bin"),
            board.join("tasks"),
            board.join("completed"),
            board.join("archive/tasks"),
            board.join("config.yml"),
        ] {
            text::destinations_outside(&root, &[&destination, &resolved(&destination)?])?;
        }
        let cargo = root.join("Cargo.toml").is_file();
        let package_path = root.join("package.json");
        let package = if !cargo && opts.test.is_none() && package_path.is_file() {
            Some(fs::read_to_string(&package_path).map_err(|e| at(&package_path, e))?)
        } else {
            None
        };
        let test = text::test_command(opts.test, cargo, package.as_deref())?.to_owned();
        let install = root.join("package-lock.json").is_file().then_some("npm ci");
        Ok(Self { home, config, root, name, base, test, image, install })
    }

    fn save(
        &self,
        prior: Option<&Existing>,
        setup: Option<&Setup>,
        given: Option<&str>,
        program: &str,
    ) -> Result<String, String> {
        let name = &self.name;
        if prior.is_some_and(|old| old.config.projects.contains_key(name.as_str())) {
            return Err(format!("project {name} is taken: pass --name with an unused project name"));
        }
        let board = self.home.boards().join(name);
        let backlog = Path::new("boards").join(name).join("backlog");
        let (prefix, new) = board_prefix(&self.home, &backlog.join("config.yml"), name, given)?;
        let start = match (prior, setup) {
            (Some(old), _) => {
                old.check_prefix(&prefix)?;
                old.text.clone()
            }
            (_, Some(setup)) => {
                setup.check_links(&self.home.tools())?;
                text::global(&setup.tools, &self.home.tools(), setup.assets.as_deref(), &setup.author)?
            }
            _ => return Err("the configuration disappeared: run mork init again".into()),
        };
        let project = text::Project { repo: &self.root, base: &self.base, test: &self.test, install: self.install };
        let full = text::add_project(&start, name, &board, &project, &self.image)?;
        let parsed = config::parse(&full)?;
        let permissions = if prior.is_some() {
            Some(fs::metadata(&self.config).map_err(|e| at(&self.config, e))?.permissions())
        } else {
            None
        };
        write_board(&self.home, &backlog, name, &prefix, new)?;
        if let Some(setup) = setup {
            setup.links(&self.home)?;
        }
        match permissions {
            Some(p) => files::write_whole_preserving(&self.config, full.as_bytes(), p),
            None => files::write_whole(&self.config, full.as_bytes()),
        }
        .map_err(|e| at(&self.config, e))?;
        Ok(self.report(&parsed, setup, &board, &prefix, program))
    }

    fn report(&self, config: &Config, setup: Option<&Setup>, board: &Path, prefix: &str, program: &str) -> String {
        let prog = command(program);
        let mut lines = vec![
            format!("Config: {}", self.config.display()),
            format!("Project: {}", self.name),
            format!("Board: {} (prefix {prefix})", board.display()),
            format!("Base: {}", self.base),
            format!("Test: {}", self.test),
            format!("Image: {}", self.image),
        ];
        if let Some(install) = self.install {
            lines.push(format!("Install: {install}"));
        }
        if let Some(setup) = setup {
            let clis = setup.tools.clis.iter().map(|cli| cli.as_str()).collect::<Vec<_>>();
            lines.push(format!("CLIs: {}", clis.join(", ")));
            lines.extend(config.mork.toolchains.iter().map(|t| format!("Toolchain: {}", t.path)));
            if setup.assets.is_none() && !setup.bundled {
                lines
                    .push("Set [mork] web_assets to the absolute path of the built web/dist for the dashboard.".into());
            }
            // A Claude login is a configured pool's: `[pools.<pool>]` with `cli = "claude"`.
            lines.extend(clis.iter().map(|cli| match *cli {
                "claude" => format!("{prog} login claude <pool>"),
                cli => format!("{prog} login {cli}"),
            }));
        } else {
            lines.push("A running Mork reads the added project at its next start.".into());
        }
        lines.push(
            "Container seats need rootless Docker (cgroup 2, systemd driver), agents.slice, and this image locally \
             (init never pulls or checks Docker; mork image build <recipe> builds one)."
                .into(),
        );
        lines.push(
            "Container seats run Claude, Codex, agy or Vibe: sign in on the host and include that CLI in the image; \
             registering an image checks neither."
                .into(),
        );
        lines.push(
            "Before starting Mork, set each pool's price as monthly under [pools.<name>] in mork.toml \
             (read only at startup): the engine never chooses a pool without one."
                .into(),
        );
        lines.push(prog);
        lines.join("\n")
    }
}

/// Registers a checkout under a private markdown board and returns the terminal report.
pub fn register(home: &Home, opts: &Options<'_>, bin: &Path, program: &str) -> Result<String, String> {
    let home = Home::new(resolved(home.root())?);
    let config = resolved(&config::path().ok_or("set MORK_CONFIG or HOME")?)?;
    let path = Path::new(opts.repo.unwrap_or("."));
    let path = path.canonicalize().map_err(|e| at(path, e))?;
    if path.starts_with(resolved(&home.clones())?) {
        return Err("cannot register a Mork agent clone".into());
    }
    let root = PathBuf::from(
        git::unlogged(&path, &["rev-parse", "--show-toplevel"]).map_err(|_| at(&path, "not a git checkout"))?,
    );
    let root = root.canonicalize().map_err(|e| at(&root, e))?;
    let existing = Existing::read(&config)?;
    if let Some(message) = existing.as_ref().and_then(|old| old.registered(&root)) {
        return Ok(message);
    }
    let registration = Registration::prepare(home, config, root, opts)?;
    let setup = if existing.is_none() { Some(Setup::detect(&registration.root, bin)?) } else { None };
    let _locks = locks(registration.home.root(), &registration.config)?;
    let current = Existing::read(&registration.config)?;
    if let Some(message) = current.as_ref().and_then(|old| old.registered(&registration.root)) {
        return Ok(message);
    }
    registration.save(current.as_ref(), setup.as_ref().filter(|_| current.is_none()), opts.prefix, program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mork_types::config::Cli;

    const PRICE_LINE: &str = "Before starting Mork, set each pool's price as monthly under [pools.<name>] in \
                              mork.toml (read only at startup): the engine never chooses a pool without one.";

    fn fixture() -> (Registration, Config, Setup, PathBuf) {
        let home = Home::new(PathBuf::from("/tmp/home"));
        let board = home.boards().join("demo");
        let reg = Registration {
            home,
            config: PathBuf::from("/tmp/config/mork.toml"),
            root: PathBuf::from("/tmp/repo"),
            name: "demo".into(),
            base: "main".into(),
            test: "cargo test".into(),
            image: "mork-demo:local".into(),
            install: None,
        };
        let tools = detect::Tools {
            clis: vec![Cli::parse("claude").unwrap(), Cli::parse("codex").unwrap()],
            links: Default::default(),
        };
        let global = text::global(&tools, Path::new("/tmp/home/tools"), None, "Test <test@example.com>").unwrap();
        let project = text::Project { repo: &reg.root, base: &reg.base, test: &reg.test, install: reg.install };
        let full = text::add_project(&global, &reg.name, &board, &project, &reg.image).unwrap();
        let cfg = config::parse(&full).unwrap();
        let setup = Setup { tools, assets: None, bundled: true, author: "Test <test@example.com>".into() };
        (reg, cfg, setup, board)
    }

    #[test]
    fn command_quotes_only_unsafe_or_empty_words() {
        assert_eq!(command("mork"), "mork");
        assert_eq!(command("./mork"), "./mork");
        assert_eq!(command("./target/release/mork"), "./target/release/mork");
        assert_eq!(command("/opt/mork v0.3.0/mork"), "'/opt/mork v0.3.0/mork'");
        assert_eq!(command("./it's/mork"), "'./it'\\''s/mork'");
        assert_eq!(command("./$HOME/mork"), "'./$HOME/mork'");
        assert_eq!(command("./a\u{00a0}b/mork"), "'./a\u{00a0}b/mork'");
        assert_eq!(command(""), "mork");
    }

    #[test]
    fn report_uses_invoked_command_and_prints_price_line_before_start() {
        let (reg, cfg, setup, board) = fixture();

        let relative = reg.report(&cfg, Some(&setup), &board, "dem", "./mork");
        let rel_lines: Vec<&str> = relative.lines().collect();
        assert!(rel_lines.contains(&"./mork login claude <pool>"));
        assert!(rel_lines.contains(&"./mork login codex"));
        assert!(rel_lines.iter().any(|l| l.contains("mork image build <recipe>")));
        assert_eq!(&rel_lines[rel_lines.len() - 2..], &[PRICE_LINE, "./mork"]);

        let bare = reg.report(&cfg, Some(&setup), &board, "dem", "mork");
        let bare_lines: Vec<&str> = bare.lines().collect();
        assert!(bare_lines.contains(&"mork login claude <pool>"));
        assert!(bare_lines.contains(&"mork login codex"));
        assert_eq!(&bare_lines[bare_lines.len() - 2..], &[PRICE_LINE, "mork"]);

        let added = reg.report(&cfg, None, &board, "dem", "/opt/my app/mork");
        let added_lines: Vec<&str> = added.lines().collect();
        assert!(!added_lines.iter().any(|l| l.contains(" login ")));
        assert!(added_lines.iter().any(|l| l.contains("mork image build <recipe>")));
        assert_eq!(&added_lines[added_lines.len() - 2..], &[PRICE_LINE, "'/opt/my app/mork'"]);
    }
}
