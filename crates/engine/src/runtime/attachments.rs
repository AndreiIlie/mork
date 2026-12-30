// The commands on a card's attachments, and what a seat's turn is given of them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mork_core::attachments as rules;
use mork_core::decide::Event;
use mork_types::attachments::Attachments;
use mork_types::job::{Mount, WallMode};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::state::{Agent, Sender};
use mork_types::{CardId, Command};
use serde_json::{Value, json};

use super::Engine;
use crate::attachments::{self, Incoming};
use crate::encoding::unbase64;
use crate::{clock, random};

// Each kept version's folder, and where a wall shows it.
type Binds = Vec<(String, String)>;

// An unwalled seat's copy in its home, under a name no seat's own files have: Mork removes it before each turn.
const COPY: &str = ".mork-attachments";

fn refused(words: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::Refused, words)
}

// The names the paths are attached under: their last parts, each once.
fn names_of(paths: &[String]) -> Result<Vec<String>, ErrorBody> {
    let mut names = BTreeSet::new();
    for path in paths {
        let name = Path::new(path).file_name().and_then(|n| n.to_str());
        let name = name.ok_or_else(|| refused(format!("{path} has no name to attach it under")))?;
        if !names.insert(name.to_owned()) {
            return Err(refused(format!("two of the paths are named {name}")));
        }
    }
    Ok(names.into_iter().collect())
}

impl Engine {
    pub(super) fn attachment_command(&mut self, conn: u64, cmd: Command, from: &Sender) -> Result<Value, ErrorBody> {
        let name = cmd.name();
        let answer = match cmd {
            Command::CardAttachFile { card, path, data, last } => {
                self.take_piece(conn, &card, (&path, &data, last.unwrap_or(false)))
            }
            Command::CardAttach { card, paths } => {
                let incoming = self.attaching.remove(&conn);
                let names = names_of(&paths)?;
                let id = rules::changeable(&self.state, &card).map_err(refused)?.id.clone();
                let incoming = incoming.filter(|i| i.card == id).ok_or_else(|| {
                    refused("no file came before it on this connection: `mork ctl card.attach` sends them")
                })?;
                incoming.holds(&names).map_err(refused)?;
                self.keep_version(&id, (&incoming, &[]), &names, from)
            }
            Command::CardDetach { card, names } => self.detach(&card, &names, from),
            Command::CardFiles { card, from: after } => self.card_files(&card, after.unwrap_or(0), from),
            _ => Err(refused("isn't a command on attachments")),
        }?;
        Ok(json!({ name: answer }))
    }

    fn take_piece(
        &mut self,
        conn: u64,
        card: &CardId,
        (path, data, last): (&str, &str, bool),
    ) -> Result<Value, ErrorBody> {
        // Put back once the piece is taken: a refused one drops all its connection sent.
        let earlier = self.attaching.remove(&conn);
        let id = rules::changeable(&self.state, card).map_err(refused)?.id.clone();
        let bytes = unbase64(data).ok_or_else(|| ErrorBody::new(ErrorCode::Invalid, "`data` isn't padded base64"))?;
        // Another card's is dropped here, before the new one makes a folder of the same name.
        let mut incoming = match earlier.filter(|i| i.card == id) {
            Some(incoming) => incoming,
            None => Incoming::new(&self.opts.home, &id, &conn.to_string())
                .map_err(|e| refused(format!("nothing can be kept: {e}")))?,
        };
        let size = incoming.take(path, &bytes, last).map_err(refused)?;
        self.attaching.insert(conn, incoming);
        Ok(json!({"size": size}))
    }

    fn detach(&mut self, card: &CardId, names: &[String], from: &Sender) -> Result<Value, ErrorBody> {
        let id = rules::changeable(&self.state, card).map_err(refused)?.id.clone();
        if names.is_empty() {
            return Err(refused("name at least one attached item"));
        }
        let set = rules::of_card(&self.state, &id);
        let has = |name: &String| set.is_some_and(|s| s.items.iter().any(|i| i.name == *name));
        if let Some(name) = names.iter().find(|n| !has(n)) {
            return Err(refused(format!("{id} has no attached item named `{name}`")));
        }
        let failed = |e: std::io::Error| refused(format!("nothing can be kept: {e}"));
        let staging = Incoming::new(&self.opts.home, &id, &random::uuid().map_err(failed)?).map_err(failed)?;
        self.keep_version(&id, (&staging, names), names, from)
    }

    fn keep_version(
        &mut self,
        id: &CardId,
        change: (&Incoming, &[String]),
        names: &[String],
        from: &Sender,
    ) -> Result<Value, ErrorBody> {
        let project = rules::changeable(&self.state, id).map_err(refused)?.project.clone();
        let old = self.state.attachments.get(id);
        let set =
            attachments::build(&self.opts.home, old, change, &project, (from, clock::now_ms())).map_err(refused)?;
        let d = self.apply(&Event::AttachmentsKept { set: Box::new(set.clone()), names: names.to_vec() });
        let answer = d.answer.unwrap_or_else(|| Err(refused("the attachments couldn't be recorded")));
        if answer.is_err() {
            attachments::discard(&self.opts.home, &set);
        }
        self.sweep_attachments();
        answer
    }

    fn card_files(&self, card: &CardId, after: u64, from: &Sender) -> Result<Value, ErrorBody> {
        let bc = rules::board_card(&self.state, card);
        let id = bc.map_or_else(|| card.clone(), |b| b.id.clone());
        let project = bc.map(|b| &b.project).or(self.state.attachments.get(&id).map(|a| &a.project));
        let project = project.ok_or_else(|| refused(format!("no configured board holds {card}")))?;
        let mork = self.ctx.config.mork.project.as_ref();
        let scope = mork_core::views::journal::scope(&self.state, from, mork).map_err(refused)?;
        if !mork_core::views::journal::reaches(scope.as_ref(), project) {
            return Err(refused(format!("{id} is no card of your project's")));
        }
        let set = rules::of_card(&self.state, &id).ok_or_else(|| refused(format!("{id} has no attachments")))?;
        Ok(rules::page(set, after))
    }

    /// Versions no longer current go once no unsettled turn has them mounted.
    pub(super) fn sweep_attachments(&self) {
        let unsettled = self.state.jobs.values().filter(|j| j.settled.is_none());
        let used: BTreeSet<PathBuf> = unsettled
            .flat_map(|j| &j.spec.mounts)
            .filter_map(|m| if let Mount::RoAt { src, .. } = m { Some(PathBuf::from(src)) } else { None })
            .collect();
        attachments::sweep(&self.opts.home, &self.state.attachments, &used);
    }

    /// Takes in our ended card whose PR the seat reviews, if the state doesn't hold it: its attachments stay the review's.
    pub(super) fn load_reviewed(&mut self, key: &mork_types::AgentKey) {
        let Some((project, pr)) = self.state.agents.get(key).and_then(|a| rules::unheld_pr(&self.state, a)) else {
            return;
        };
        match self.store.cards_of_pr(project, pr) {
            Ok(cards) => self.load(&mork_core::state::unloaded::Wanted { cards, ..Default::default() }),
            Err(e) => self.log(&format!("{key}: the card of PR {pr} couldn't be read: {e}")),
        }
    }

    /// The seat's attachments, each kept version found as recorded.
    pub(super) fn checked_attachments(&self, a: &Agent) -> Result<Vec<&Attachments>, String> {
        let sets = rules::of_seat(&self.state, a);
        sets.iter().try_for_each(|set| attachments::check(&self.opts.home, set))?;
        Ok(sets)
    }

    /// Hands a host turn its attachments: a walled one Mork's copy, bound read-only, and an unwalled one a copy of its
    /// own in its home, never told where Mork's is. Returns the binds and the folder's path in the turn.
    pub(super) fn host_attachments(
        &self,
        a: &Agent,
        wall: WallMode,
        seat_home: &Path,
    ) -> Result<(Binds, Option<String>), String> {
        let sets = self.checked_attachments(a)?;
        if wall == WallMode::None {
            let root = seat_home.join(COPY);
            attachments::copy_to(&self.opts.home, &sets, &root, true)?;
            return Ok((Vec::new(), (!sets.is_empty()).then(|| root.display().to_string())));
        }
        let bind = |set: &&Attachments| {
            let src = attachments::at(&self.opts.home, set).display().to_string();
            (src, format!("{}/{}", rules::AT, set.card))
        };
        Ok((sets.iter().map(bind).collect(), (!sets.is_empty()).then(|| rules::AT.to_owned())))
    }
}
