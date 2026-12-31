// The manual covers what all containers share. Each seat also needs the details of its own clone and ports.

use mork_types::card::{Card, Mode};
use mork_types::config::{Ports, ProjectConfig};
use mork_types::reply::Role;
use mork_types::state::Agent;

use super::{clones, holds, of_seat, rounds};
use crate::decide::Ctx;
use crate::messages::places::card_of;
use crate::state::State;

/// The clone, project commands and loopback ports for this seat's opening prompt.
pub(crate) fn section(state: &State, a: &Agent, ctx: Ctx<'_>) -> String {
    if !holds(state, a) {
        return String::new();
    }
    let card = card_of(state, &a.place).and_then(|c| state.cards.get(&c));
    let opened = of_seat(state, a).map(|c| c.host_ports.clone()).unwrap_or_default();
    // The preview's isn't the host's: the line on the preview says what answers there.
    let given = card.and_then(|c| c.port).map_or(opened.clone(), |port| Ports::without(&opened, port));
    let ports: Vec<String> = given.iter().map(Ports::to_string).collect();
    let local = if ports.is_empty() {
        "Mork forwards no host loopback ports here.\n".to_owned()
    } else {
        format!(
            "These ports of the host's own loopback are on `127.0.0.1` here, at the same numbers: {}. Name \
             `127.0.0.1`, not `localhost`. A connection closed at once means that nothing answers there, or that the \
             port was withdrawn or is one of Mork's own. Mork forwards no other host loopback ports.\n",
            ports.join(", ")
        )
    };
    let Some(c) = card.filter(|c| clones::owns(c)) else { return String::new() };
    format!("\n## Your clone and ports\n\n{}{local}", clone_words(a, c, ctx))
}

// What a container seat finds in its container: its clone, what becomes of what it writes there, and what Mork put
// beside it.
fn clone_words(a: &Agent, c: &Card, ctx: Ctx<'_>) -> String {
    let place = clones::place(&c.project);
    let builds = a.key == clones::builder(&c.id);
    let mut out = if rounds::reviews(c) {
        review_words(&place, c)
    } else if c.mode == Mode::Report {
        report_words(&place)
    } else {
        let hosted = ctx.config.projects.get(&c.project).is_some_and(|p| p.forge.hosted());
        card_words(&place, builds, hosted)
    };
    if a.role != Role::Reviewer && c.lookback.is_some() {
        out.push_str("The look-back's inputs are in `/run/mork/inputs/`.\n");
    }
    out.push_str(&commands(ctx.config.projects.get(&c.project), builds));
    out
}

fn report_words(place: &str) -> String {
    format!(
        "Your clone is your own, at `{place}`, and your turns start there. It stands at the commit chosen when the \
         report started, on a detached head and with no remote, and does not follow later base advances. No other \
         seat sees it, and none of the host's own checkouts is here.\n\
         What you write there is scratch: Mork takes no commit and saves no `.git/mork/handoff/` files from it, and \
         when the seat or report ends, or Docker loses the container, all of it goes.\n"
    )
}

fn card_words(place: &str, builds: bool, hosted: bool) -> String {
    let pr = if builds && hosted { ", or a PR's head you are to merge as `pr/<short commit>`" } else { "" };
    let own = format!(
        "Your card's clone is your own, at `{place}`, and your turns start there. Its `.git/mork/handoff/` is there too. \
         No other seat sees it, and none of the host's own checkouts is here. It has no remote: Mork brings commits in \
         as `origin/...`{pr}.\n"
    );
    let use_of = if builds {
        "Until your plan is approved, change nothing in it: Mork then opens the checkout only where it left it, with a \
         clean tree. From then on it is yours to write. After each turn Mork reads its status and takes your new \
         commits; a commit made anywhere else is never taken.\n"
    } else {
        "What you write there is scratch: Mork takes no commit from it. The builder's last captured commit comes in as \
         `origin/<branch>`, and your own files stay as they are.\n"
    };
    own + use_of
}

fn review_words(place: &str, c: &Card) -> String {
    let base = if c.pr.is_some() { "`origin/<dest>` (the PR's destination)" } else { "`origin/<base>`" };
    let after = if c.pr.is_some() && crate::reviews::gate::subject_of(c).is_none() {
        "When this review finishes, its container stops and stays while the PR stays open (keeping `.git/mork/` and \
         ignored files for later heads) until the PR closes, an incompatible upgrade discards it, or Docker loses it; \
         Mork saves no `.git/mork/handoff/` from it."
    } else {
        "When the review ends, or Docker loses the container, all of it goes, `.git/mork/handoff/` too."
    };
    format!(
        "Your clone is your own, at `{place}`, and your turns start there. It stands at the commit of the review's \
         latest round, on no branch and with no remote: `origin/<branch>` is that commit, {base} the round's base and \
         `refs/rounds/<n>` the round before. No other seat sees it, and none of the host's own checkouts is here.\n\
         Mork takes no commit from it, only the folders of findings under `.git/mork/findings/`: your own go out with \
         your verdict, and the ones under `existing/` are put there as a turn starts. What an earlier round left under \
         `new/` goes out with your next verdict too: delete what no longer holds. A script in another seat's \
         finding runs in your container, with all that this container can read and reach: read it before you run it.\n\
         Each new round makes the clone again in place at its own commit: what you keep under `.git/mork/` stays, but \
         for `existing/`, and so do the files that Git ignores, an earlier round's build output among them. Every \
         other file, commit, branch and setting of yours in it goes, so stop a script that writes there before your \
         turn ends. {after}\n"
    )
}

fn commands(project: Option<&ProjectConfig>, builds: bool) -> String {
    let Some(p) = project else { return String::new() };
    let checks = p.active_checks().map(mork_types::config::Checks::command);
    let test = Some(p.test.as_str()).filter(|t| !t.trim().is_empty());
    let named: Vec<String> = [("install", p.install.as_deref()), ("checks", checks)]
        .into_iter()
        .filter_map(|(what, command)| command.map(|c| format!("{what} `{c}`")))
        .collect();
    if named.is_empty() && test.is_none() {
        return String::new();
    }
    let whose = match (builds, p.install.is_some()) {
        (true, has_install) => {
            let apart = if p.forge.hosted() && (checks.is_some() || test.is_some()) { RUNS_APART } else { "" };
            own_runs(has_install, checks.is_some(), test.is_some()) + apart
        }
        (false, true) => NO_INSTALL.to_owned(),
        (false, false) => String::new(),
    };
    let yours = if named.is_empty() {
        String::new()
    } else {
        let named = named.join(", ");
        format!("The project's commands, for you to run directly in the clone when you need them: {named}.\n")
    };
    yours + &test.map(suite_words).unwrap_or_default() + &whose
}

fn suite_words(command: &str) -> String {
    format!(
        "The project's full test suite is `{command}`. Don't run it: Mork runs it itself during verification, and only \
         that run counts. The command shows which test runner the project uses: with that runner, run only the tests \
         of what you touched or need to prove.\n"
    )
}

fn own_runs(install: bool, checks: bool, test: bool) -> String {
    let mut parts = Vec::new();
    if install {
        parts.push("the install before your first turn");
    }
    let after = match (checks, install && test, test) {
        (true, true, true) => {
            Some("after your last `built` the checks, then the install and the whole suite, on the commit it took")
        }
        (true, false, true) => Some("after your last `built` the checks, then the whole suite, on the commit it took"),
        (true, _, false) => Some("after your last `built` the checks, on the commit it took"),
        (false, true, true) => Some("after your last `built` the install and the whole suite, on the commit it took"),
        (false, false, true) => Some("after your last `built` the whole suite, on the commit it took"),
        (false, _, false) => None,
    };
    if let Some(after) = after {
        parts.push(after);
    }
    let singular = (install && !checks && !test) || (!install && !checks && test);
    let (them, they) = if singular { ("it", "it runs") } else { ("them", "they run") };
    format!(
        "Mork runs {them} in this clone itself: {}. Your turns wait while {they}. A result counts only if HEAD and \
         `git status` are as clean after it as before, new files included. So stop your scripts before you end \
         `built`, and have Git ignore what your tools leave.\n",
        parts.join(", and ")
    )
}

const RUNS_APART: &str = "A commit that Mork makes itself on your PR's head, once the base moved after an approval or somebody \
else pushed there, is checked and tested in a container of its own that no seat has. Its failure comes to you.\n";

const NO_INSTALL: &str = "Mork installed nothing in your clone: run the install yourself if your work needs it.\n";

pub(super) fn restarted() -> String {
    String::from(
        "Docker stopped your container since your last turn, and Mork started it again. Your files and session are as you \
         left them, and every script you had left running has ended.\n\n",
    )
}

pub(super) fn unshown(images: usize) -> String {
    if images == 0 {
        return String::new();
    }
    format!(
        "{images} image(s) came with this turn's news and can't be shown in a container: ask for a description if you need \
         one.\n\n"
    )
}
