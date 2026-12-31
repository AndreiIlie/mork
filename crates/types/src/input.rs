//! Reading a line typed in a place (5.10): a command, a place to go to, or a note saying what
//! is wrong. It changes nothing; the buttons go through it too.

use serde::{Deserialize, Serialize};

use crate::Command;
use crate::catalog::{self, CommandSpec};
use crate::command::Delivery;
use crate::target::{self, Cards, Reading};

/// Where the line is typed: the place, its card, who plain text goes to (empty: whoever the
/// engine gives the place's unaddressed words to).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub place: String,
    pub card: Option<String>,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<crate::AskId>,
}

/// What a line means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// A command of 1.13, to send once.
    Send(Command),
    /// `/open <card>`: go there; nothing is sent.
    Open(String),
    /// `/help`: every command and key; nothing is sent.
    Help,
    /// `/usage`: 1.13's `usage`, a read, shown in the place's area.
    Usage(Command),
    /// What is wrong with it; nothing is sent.
    Note(String),
    /// An empty line.
    Nothing,
}

// A start always names its target card, regardless of the room where it is sent.
const NAMES_ITS_CARD: [&str; 1] = ["start"];

/// Reads a line typed in a place.
pub fn parse(line: &str, ctx: &Context, cards: Cards<'_>) -> Parsed {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Parsed::Nothing;
    }
    match trimmed.strip_prefix('/') {
        Some(rest) => slash(rest, ctx, cards),
        None => say(trimmed, &[], ctx),
    }
}

/// Reads a draft: its line and the images pasted into it (fac-31). A plain line carries them,
/// and so do images alone; a `/` line is read as `parse` reads it, without them.
pub fn draft(line: &str, images: &[String], ctx: &Context, cards: Cards<'_>) -> Parsed {
    let trimmed = line.trim();
    if images.is_empty() || trimmed.starts_with('/') {
        return parse(line, ctx, cards);
    }
    say(trimmed, images, ctx)
}

/// Applies the requested delivery to a draft. A command submitted with Send now stays in the editor.
pub fn submission(
    line: &str,
    images: &[String],
    ctx: &Context,
    now: bool,
    cards: Cards<'_>,
) -> Result<Parsed, &'static str> {
    if now && line.trim_start().starts_with('/') {
        return Err("✗ send now sends a message, not a command: nothing sent");
    }
    let mut parsed = draft(line, images, ctx, cards);
    if now && let Parsed::Send(Command::Say { delivery, .. }) = &mut parsed {
        *delivery = Some(Delivery::Now);
    }
    Ok(parsed)
}

// The engine says whether a leading `@name` reaches anyone (3.4.5).
fn say(text: &str, images: &[String], ctx: &Context) -> Parsed {
    let (to, text) = match text.strip_prefix('@').map(|r| r.split_once(char::is_whitespace).unwrap_or((r, ""))) {
        Some(("", _)) => return Parsed::Note("✗ @ needs a name: @foreman".into()),
        Some((name, rest)) => (name.to_owned(), rest.trim()),
        None => (ctx.to.clone(), text),
    };
    if text.is_empty() && images.is_empty() {
        return Parsed::Note(format!("✗ nothing to say to {to}: nothing sent"));
    }
    let ask = ctx.ask.clone().filter(|_| {
        to == ctx.to || to.strip_prefix(&ctx.place).and_then(|s| s.strip_prefix('/')) == Some(ctx.to.as_str())
    });
    let to = (!to.is_empty()).then_some(to);
    let images = (!images.is_empty()).then(|| images.to_vec());
    Parsed::Send(Command::Say {
        place: ctx.place.as_str().into(),
        to,
        text: text.to_owned(),
        images,
        kind: None,
        delivery: None,
        ask,
        choice: None,
    })
}

fn slash(rest: &str, ctx: &Context, cards: Cards<'_>) -> Parsed {
    let words = match shell_words(rest) {
        Ok(w) => w,
        Err(e) => return Parsed::Note(format!("✗ {e}: nothing sent")),
    };
    let Some((name, args)) = words.split_first() else {
        return Parsed::Note("✗ a command needs its name: /help lists them".into());
    };
    match name.as_str() {
        "help" => return Parsed::Help,
        "usage" if args.is_empty() => return Parsed::Usage(Command::Usage {}),
        "open" => {
            return match args {
                [card] => open(card, cards),
                _ => Parsed::Note("✗ /open takes one card: /open ex-550".into()),
            };
        }
        _ => {}
    }
    let Some(spec) = catalog::find(name) else {
        return Parsed::Note(format!("✗ /{name} is no command: /help lists them"));
    };
    // A start's words go to the shared reader as typed: the card first, then those it carries (fac-563).
    let args = if NAMES_ITS_CARD.contains(&spec.name) { Ok(args.to_vec()) } else { fill(spec, args, ctx, cards) };
    match args.and_then(|args| crate::words::command(spec, &args)) {
        Ok(v) => read(&v),
        Err(e) => Parsed::Note(format!("✗ {e}: nothing sent")),
    }
}

fn open(card: &str, cards: Cards<'_>) -> Parsed {
    match target::read(card, cards) {
        Ok(Reading::Target(id)) => Parsed::Open(id),
        Ok(Reading::Text) => Parsed::Open(card.to_owned()),
        Ok(Reading::Malformed) => Parsed::Note(format!("✗ `{card}` is not a card ID: nothing opened")),
        Err(e) => Parsed::Note(format!("✗ {e}: nothing opened")),
    }
}

fn read(v: &serde_json::Value) -> Parsed {
    match Command::parse(v) {
        Ok(Command::Usage {}) => Parsed::Usage(Command::Usage {}),
        Ok(c) => Parsed::Send(c),
        Err(e) => Parsed::Note(format!("✗ {}: nothing sent", e.message)),
    }
}

// A `/` line's words, as `mork ctl`'s shell splits them (5.10.2). A quote opens a stretch only at a
// word's start, so an apostrophe inside a word (`it's`) stays a letter.
fn shell_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('\''), c) => word.get_or_insert_with(String::new).push(c),
            (_, '\\') => {
                if let Some(next) = chars.next() {
                    word.get_or_insert_with(String::new).push(next);
                }
            }
            (Some(_), c) => word.get_or_insert_with(String::new).push(c),
            (None, '"' | '\'') if word.is_none() => {
                quote = Some(c);
                word = Some(String::new());
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_with(String::new).push(c),
        }
    }
    if quote.is_some() {
        return Err("a quote isn't closed".into());
    }
    words.extend(word);
    Ok(words)
}

fn fill(spec: &CommandSpec, args: &[String], ctx: &Context, cards: Cards<'_>) -> Result<Vec<String>, String> {
    let (mut named, mut positional) = split(spec, args);
    for (_, value) in named.iter_mut().filter(|(n, _)| matches!(n.as_str(), "card" | "place" | "agent")) {
        if let Some(v) = value {
            *v = target::resolved(v, cards)?;
        }
    }
    // `/fresh foreman` or `/pick foreman` in a room is its card's foreman; in main, main's own
    // (fac-25, fac-96).
    if (spec.name == "fresh" || spec.name == "pick")
        && let Some(w) = positional.first_mut()
    {
        *w = match w.contains('/') {
            true => target::resolved(w, cards)?,
            false => format!("{}/{w}", ctx.card.as_deref().unwrap_or(&ctx.place)),
        };
    }
    let given = |named: &[Named], f: &str| named.iter().any(|(n, _)| n == f);
    let first_required = spec.fields.iter().find(|f| !f.optional).map(|f| f.name);
    let optional_card = spec.fields.iter().any(|f| f.optional && f.name == "card");
    let field = first_required
        .or(optional_card.then_some("card"))
        .filter(|f| matches!(*f, "card" | "place") && !given(&named, f));
    let named_here = match field {
        Some(field) => names_target(spec, field, &mut positional, cards)?,
        None => false,
    };
    if let Some(first) = first_required {
        let from_here = match first {
            "place" => Some(ctx.place.clone()),
            "card" => ctx.card.clone(),
            _ => None,
        };
        if let Some(v) = from_here.filter(|_| !given(&named, first) && !named_here) {
            positional.insert(0, v);
        }
    }
    if optional_card && !given(&named, "card") {
        // A word for a required field, or the place the room filled in, is never taken again as
        // the card: only a command with no required field gives it its first word (`/stop w-30`).
        if first_required.is_none() && named_here {
            named.push(("card".into(), Some(positional.remove(0))));
        } else if let Some(card) = ctx.card.clone().filter(|_| !given(&named, "agent")) {
            named.push(("card".into(), Some(card)));
        }
    }
    let mut out = positional;
    for (n, v) in named {
        out.push(format!("--{n}"));
        out.extend(v);
    }
    Ok(out)
}

// Whether the first word names the command's card or place, which it is then spelled as. One meant as a card ID
// that isn't one is refused: read as text, it would leave the command to the room's card.
fn names_target(spec: &CommandSpec, field: &str, positional: &mut [String], cards: Cards<'_>) -> Result<bool, String> {
    let Some(word) = positional.first_mut() else { return Ok(false) };
    match target::read(word, cards)? {
        Reading::Target(id) if field == "place" || !id.contains('/') => {
            *word = id;
            Ok(true)
        }
        Reading::Target(_) | Reading::Malformed => {
            Err(format!("`{word}` is not a card ID{}", as_text(spec, field).unwrap_or_default()))
        }
        Reading::Text => Ok(false),
    }
}

// How the first word is sent as text instead, when the field after the target is free text.
fn as_text(spec: &CommandSpec, target: &str) -> Option<String> {
    let free = |f: &&catalog::Field| crate::words::FREE_TEXT.contains(&f.name);
    let mut rest = spec.fields.iter().filter(|f| f.name != target);
    let field = match rest.clone().find(|f| !f.optional) {
        Some(required) => Some(required).filter(free),
        None => rest.find(free),
    }?;
    Some(format!("; to send it as text, use `/{} --{} \"…\"`", spec.name, field.name))
}

type Named = (String, Option<String>);

fn split(spec: &CommandSpec, args: &[String]) -> (Vec<Named>, Vec<String>) {
    let mut named = Vec::new();
    let mut positional = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let Some(name) = a.strip_prefix("--") else {
            positional.push(a.clone());
            continue;
        };
        let boolean = spec.fields.iter().any(|field| field.name == name && field.ty == catalog::FieldType::Bool);
        let value = if boolean { None } else { it.next().cloned() };
        named.push((name.to_owned(), value));
    }
    (named, positional)
}

/// Whether a place is a card's challenge place, its foreman's and planner's exchange: the window opens it nowhere
/// (fac-633), `history` and `watch` read it.
pub fn shown_nowhere(place: &str) -> bool {
    place.split_once('/').is_some_and(|(card, rest)| rest == "challenge" && target::names_a_card(card))
}

/// Gives the operator the history command for a place that cannot be opened in the dashboard.
pub fn open_refusal(place: &str) -> Option<String> {
    shown_nowhere(place).then(|| format!(
        "✗ {place} is the foreman's and planner's exchange, which the window shows nowhere: `mork ctl history {place}` reads it"
    ))
}
