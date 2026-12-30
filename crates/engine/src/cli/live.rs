//! A live turn's stdin (fac-389): its prompt, then each message delivered while it works, spoken as its CLI reads
//! them. Claude stages each with `shouldQuery: false` for its next call; Codex's app-server steers its turn.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use mork_types::config::Effort;
use mork_types::job::Live;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{appserver, vibe};
use crate::clock;

/// A message delivered into a running turn: `input/<seq>.json` in its folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub uuid: String,
    pub text: String,
    /// The images' paths, as the turn sees them.
    pub images: Vec<String>,
}

/// Message `seq`'s id in job `job`'s stream: a UUID, as the CLIs take, whose first 24 characters only that job's
/// messages share.
pub fn message_uuid(job: &str, seq: u64) -> String {
    let h = job.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let (a, b, c, d) = (h >> 32, (h >> 16) & 0xffff, (h >> 4) & 0xfff, h & 0xfff);
    format!("{a:08x}-{b:04x}-4{c:03x}-8{d:03x}-{:012x}", seq & 0xffff_ffff_ffff)
}

/// The seq of one of job `job`'s message ids; none for any other id, as the prompt's own.
pub fn seq_of(job: &str, uuid: &str) -> Option<u64> {
    let own = message_uuid(job, 0);
    let (prefix, tail) = (uuid.get(..24)?, uuid.get(24..)?);
    if prefix != &own[..24] || tail.len() != 12 {
        return None;
    }
    u64::from_str_radix(tail, 16).ok()
}

/// Drives a live turn's stdin until Claude's result or Codex's/Vibe's turn end.
#[derive(Debug)]
pub enum Driver {
    Claude { session: String, done: bool },
    Codex(Box<Codex>),
    Vibe(Box<vibe::Vibe>),
    Agy,
}

/// Opens the thread and turn before sending the messages waiting for it.
#[derive(Debug)]
pub struct Codex {
    prompt: String,
    images: Vec<String>,
    schema: Option<Value>,
    thread: Option<String>,
    turn: Option<String>,
    waiting: VecDeque<Delivery>,
    next_id: u64,
    done: bool,
    retrying: bool,
    model: Option<String>,
    effort: Option<Effort>,
    resumes: Option<String>,
    // The account a container's Codex must show before it is given its thread, and when it is asked once more.
    account: Option<String>,
    again: Option<(Instant, u64)>,
    refused: Option<String>,
}

const THREAD_ID: u64 = 2;
const TURN_ID: u64 = 3;
// Each time it is asked for its account has the next number, up to the third.
const ACCOUNT_ID: u64 = 4;
const LAST_ACCOUNT_ID: u64 = 6;
const ASKED_AGAIN: Duration = Duration::from_secs(5);
// Steers are numbered from here, apart from the requests that start the turn.
const FIRST_STEER: u64 = 100;

impl Driver {
    /// Returns the driver and its opening lines. Claude's schema is already on its command line. A Codex given an
    /// `account` gets no thread before it shows that it runs on it.
    pub fn start(live: &Live, prompt: &str, schema: Option<Value>, account: Option<String>) -> (Self, Vec<String>) {
        match live {
            Live::Claude { session } => {
                let first = json!({"type": "user", "session_id": session, "parent_tool_use_id": null,
                    "message": {"role": "user", "content": prompt}});
                (Self::Claude { session: session.clone(), done: false }, vec![first.to_string()])
            }
            Live::Codex { thread, images, model, effort } => {
                let codex = Codex {
                    prompt: prompt.to_owned(),
                    images: images.clone(),
                    schema,
                    thread: None,
                    turn: None,
                    waiting: VecDeque::new(),
                    next_id: FIRST_STEER,
                    done: false,
                    retrying: false,
                    model: model.clone(),
                    effort: *effort,
                    resumes: thread.clone(),
                    account,
                    again: None,
                    refused: None,
                };
                let lines = codex.start();
                (Self::Codex(Box::new(codex)), lines)
            }
            // The job's input is its one line already.
            Live::Agy => (Self::Agy, vec![prompt.trim_end().to_owned()]),
            Live::Vibe { session, new_session, cwd, images, model, effort, web, style } => {
                let params = vibe::StartParams {
                    session: session.as_deref(),
                    new_session: new_session.as_deref(),
                    cwd,
                    images,
                    model,
                    effort: *effort,
                    web: *web,
                    style: style.as_deref(),
                };
                let (vibe, lines) = vibe::Vibe::start(params, prompt, schema);
                (Self::Vibe(Box::new(vibe)), lines)
            }
        }
    }

    /// One complete line of the turn's stream: what it answers.
    pub fn output(&mut self, line: &str) -> Vec<String> {
        let Ok(ev) = serde_json::from_str::<Value>(line) else { return Vec::new() };
        match self {
            Self::Claude { done, .. } => {
                // Nothing staged after the first result is read by this turn.
                if ev.get("type").and_then(Value::as_str) == Some("result") {
                    *done = true;
                }
                Vec::new()
            }
            Self::Codex(c) => c.output(&ev),
            Self::Vibe(v) => v.output(&ev),
            Self::Agy => Vec::new(),
        }
    }

    /// A message delivered: Claude's input line, or queued for Codex when its turn can take it.
    pub fn deliver(&mut self, d: Delivery) -> Vec<String> {
        match self {
            Self::Claude { done: true, .. } | Self::Agy => Vec::new(),
            Self::Claude { session, .. } => {
                // Staged for the model's next call, as a person's words: no turn of its own (fac-389).
                let line = json!({"type": "user", "uuid": d.uuid, "session_id": session, "parent_tool_use_id": null,
                    "client_composed": true, "origin": {"kind": "human"}, "shouldQuery": false, "priority": "next",
                    "message": {"role": "user", "content": d.text}});
                vec![line.to_string()]
            }
            Self::Codex(c) if c.done => Vec::new(),
            Self::Codex(c) => {
                c.waiting.push_back(d);
                Vec::new()
            }
            Self::Vibe(v) => {
                v.deliver(d);
                Vec::new()
            }
        }
    }

    /// What time alone brings: the next ask for Codex's account, or the end of a Vibe turn that confirms nothing.
    pub fn due(&mut self) -> Option<String> {
        let c = match self {
            Self::Codex(c) => c,
            Self::Vibe(v) => {
                v.overdue();
                return None;
            }
            Self::Claude { .. } | Self::Agy => return None,
        };
        let (_, id) = c.again.take_if(|(at, _)| clock::elapsed(*at) >= ASKED_AGAIN)?;
        Some(asks_account(id))
    }

    /// Numbers the next steer after one that an earlier driver of the turn sent.
    pub fn steered(&mut self, id: u64) {
        match self {
            Self::Codex(c) => c.next_id = c.next_id.max(id + 1),
            Self::Vibe(v) => v.steered(id),
            Self::Claude { .. } | Self::Agy => {}
        }
    }

    /// Why the turn's CLI wasn't given its task.
    pub fn refused(&self) -> Option<&str> {
        match self {
            Self::Codex(c) => c.refused.as_deref(),
            Self::Vibe(v) => v.refused(),
            Self::Claude { .. } | Self::Agy => None,
        }
    }

    /// Whether a queued steer can begin writing to the turn now.
    pub fn can_steer(&self) -> bool {
        match self {
            Self::Claude { .. } | Self::Agy => false,
            Self::Codex(c) => c.thread.is_some() && c.turn.is_some() && !c.done && !c.retrying,
            Self::Vibe(v) => v.can_steer(),
        }
    }

    /// The next steer, if the turn is taking them.
    pub fn steer(&mut self) -> Option<String> {
        if !self.can_steer() {
            return None;
        }
        match self {
            Self::Claude { .. } | Self::Agy => None,
            Self::Codex(c) => c.steer(),
            Self::Vibe(v) => v.steer(),
        }
    }

    /// Optional clean interrupt request before tearing down the job's wall.
    pub fn interrupt(&mut self) -> Option<String> {
        match self {
            Self::Vibe(v) => v.interrupt(),
            Self::Claude { .. } | Self::Codex(_) | Self::Agy => None,
        }
    }

    /// Nothing more is written: its stdin is closed.
    pub fn done(&self) -> bool {
        match self {
            Self::Claude { done, .. } => *done,
            Self::Codex(c) => c.done,
            Self::Vibe(v) => v.done(),
            Self::Agy => false,
        }
    }

    /// Whether its input ends as soon as its opening lines are written.
    pub fn ends_at_once(&self) -> bool {
        matches!(self, Self::Agy)
    }
}

fn asks_account(id: u64) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": "account/read", "params": {}}).to_string()
}

impl Codex {
    // The initialize handshake, then the thread, or first the question which account this is.
    fn start(&self) -> Vec<String> {
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "clientInfo": {"name": "mork", "title": "mork", "version": "1"},
            "capabilities": {"experimentalApi": false}}});
        let initialized = json!({"jsonrpc": "2.0", "method": "initialized"});
        let next = if self.account.is_some() { asks_account(ACCOUNT_ID) } else { self.open() };
        vec![init.to_string(), initialized.to_string(), next]
    }

    // The thread resumed on this job's selection, whose metadata's model and effort would otherwise win over the
    // command line's (fac-637), else a new one in the process's folder.
    fn open(&self) -> String {
        let open = match &self.resumes {
            Some(t) => {
                let mut params = json!({"threadId": t});
                if let Some(model) = &self.model {
                    params["model"] = json!(model);
                }
                if let Some(effort) = self.effort {
                    params["config"] = json!({"model_reasoning_effort": effort.as_str()});
                }
                json!({"jsonrpc": "2.0", "id": THREAD_ID, "method": "thread/resume", "params": params})
            }
            None => json!({"jsonrpc": "2.0", "id": THREAD_ID, "method": "thread/start", "params": {}}),
        };
        open.to_string()
    }

    // Its answer to `account/read`: the thread is opened on the expected account alone.
    fn shown(&mut self, id: u64, ev: &Value) -> Vec<String> {
        let said = |p: &str| ev.pointer(p).and_then(Value::as_str);
        let user = said("/result/userId").filter(|_| said("/result/account/type") == Some("chatgpt"));
        let shown = said("/result/workspaceRouting/chatgptAccountId").zip(user);
        self.again = None;
        match shown.map(|(account, user)| format!("{account}/{user}")) {
            Some(shown) if self.account.as_ref() == Some(&shown) => return vec![self.open()],
            Some(_) => {
                self.refused = Some(
                    "Codex in the container signed in to another account than this host's Codex login, so the task wasn't \
                     sent"
                        .into(),
                );
            }
            None if id < LAST_ACCOUNT_ID => {
                self.again = Some((clock::instant(), id + 1));
                return Vec::new();
            }
            None => {
                let why: String = said("/error/message").unwrap_or("it named none").chars().take(200).collect();
                self.refused = Some(format!(
                    "Codex in the container didn't show the account of this host's Codex login, so the task wasn't sent: \
                     its provider can't be reached from the container, or refused the login. Codex said: {why}"
                ));
            }
        }
        self.done = true;
        Vec::new()
    }

    fn output(&mut self, ev: &Value) -> Vec<String> {
        if self.done {
            return Vec::new();
        }
        let id = ev.get("id");
        if let Some(method) = ev.get("method").and_then(Value::as_str) {
            // A request of the server's waits on an answer nobody here gives but this refusal.
            if let Some(id) = id {
                let no = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported"}});
                return vec![no.to_string()];
            }
            // A child's completion must leave the parent's stdin open (fac-526).
            if let (Some(root), Some(thread)) =
                (self.thread.as_deref(), ev.pointer("/params/threadId").and_then(Value::as_str))
                && root != thread
            {
                return Vec::new();
            }
            self.notification(method, &ev["params"]);
            return Vec::new();
        }
        match id.and_then(Value::as_u64) {
            Some(id @ ACCOUNT_ID..=LAST_ACCOUNT_ID) if self.account.is_some() => self.shown(id, ev),
            Some(THREAD_ID) => match ev.pointer("/result/thread/id").and_then(Value::as_str) {
                Some(t) => {
                    self.thread = Some(t.to_owned());
                    vec![self.turn_start(t)]
                }
                None => {
                    self.done = true;
                    Vec::new()
                }
            },
            Some(TURN_ID) if ev.get("error").is_some() => {
                self.done = true;
                Vec::new()
            }
            Some(TURN_ID) => {
                self.turn_known(ev.pointer("/result/turn/id"));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) {
        match method {
            "turn/started" => self.turn_known(params.pointer("/turn/id")),
            "turn/completed" => self.done = true,
            "error" if appserver::will_retry(params) => self.retrying = true,
            _ if self.retrying && appserver::model_progress(method, params).is_some() => self.retrying = false,
            _ => {}
        }
    }

    fn turn_start(&self, thread: &str) -> String {
        let mut input = vec![json!({"type": "text", "text": self.prompt})];
        input.extend(self.images.iter().map(|p| json!({"type": "localImage", "path": p})));
        let mut params = json!({"threadId": thread, "input": input});
        if let Some(schema) = &self.schema {
            params["outputSchema"] = schema.clone();
        }
        if let Some(model) = &self.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = self.effort {
            params["effort"] = json!(effort.as_str());
        }
        json!({"jsonrpc": "2.0", "id": TURN_ID, "method": "turn/start", "params": params}).to_string()
    }

    fn turn_known(&mut self, turn: Option<&Value>) {
        if self.turn.is_none() {
            self.turn = turn.and_then(Value::as_str).map(str::to_owned);
        }
    }

    // The input id ties the stream's read receipt back to the original message.
    fn steer(&mut self) -> Option<String> {
        let (thread, turn) = (self.thread.as_deref()?, self.turn.as_deref()?);
        let delivery = self.waiting.pop_front()?;
        let mut input = vec![json!({"type": "text", "text": delivery.text})];
        input.extend(delivery.images.iter().map(|p| json!({"type": "localImage", "path": p})));
        let params =
            json!({"threadId": thread, "expectedTurnId": turn, "input": input, "clientUserMessageId": delivery.uuid});
        let id = self.next_id;
        self.next_id += 1;
        Some(json!({"jsonrpc": "2.0", "id": id, "method": "turn/steer", "params": params}).to_string())
    }
}
