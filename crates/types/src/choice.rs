//! The engine's choice of a seat's model and effort (fac-835): difficulty ratings and the shipped score table.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::{Cli, Effort};

const RANGE: &str = "a number from 1.0 to 5.9 with at most one decimal";

/// A difficulty rating from 1.0 to 5.9: its whole number one of five steps, its decimal how far it leans to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "f64", try_from = "f64")]
pub struct Rating(u8);

impl Rating {
    /// The rating of `tenths`, from 10 to 59.
    pub fn of_tenths(tenths: u8) -> Option<Self> {
        (10..=59).contains(&tenths).then_some(Self(tenths))
    }

    /// The rating of a number with at most one decimal.
    pub fn of_value(x: f64) -> Option<Self> {
        let tenths = (x * 10.0).round();
        if (x * 10.0 - tenths).abs() > 1e-6 || !(10.0..=59.0).contains(&tenths) {
            return None;
        }
        // why: a whole number checked between 10 and 59 converts exactly.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Self::of_tenths(tenths as u8)
    }

    /// Reads `3`, `3.0` or `3.5`.
    pub fn parse(word: &str) -> Result<Self, String> {
        let bad = || format!("`{word}` isn't a rating: {RANGE}");
        let (whole, tenth) = word.split_once('.').unwrap_or((word, "0"));
        if whole.len() != 1 || tenth.len() != 1 {
            return Err(bad());
        }
        let (Ok(w), Ok(t)) = (whole.parse::<u8>(), tenth.parse::<u8>()) else { return Err(bad()) };
        Self::of_tenths(w * 10 + t).ok_or_else(bad)
    }

    /// Its step, 1 to 5.
    pub fn step(self) -> u8 {
        self.0 / 10
    }

    /// How far it leans toward the next step, 0.0 to 0.9.
    pub fn lean(self) -> f64 {
        f64::from(self.0 % 10) / 10.0
    }

    /// Its number, as written.
    pub fn value(self) -> f64 {
        f64::from(self.0) / 10.0
    }
}

impl fmt::Display for Rating {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0 / 10, self.0 % 10)
    }
}

impl From<Rating> for f64 {
    fn from(r: Rating) -> Self {
        r.value()
    }
}

impl TryFrom<f64> for Rating {
    type Error = String;

    fn try_from(x: f64) -> Result<Self, String> {
        Self::of_value(x).ok_or_else(|| format!("`{x}` isn't a rating: {RANGE}"))
    }
}

/// A topic a seat's task is rated by; their order breaks a tie between equal ratings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Topic {
    Ui,
    Backend,
    Data,
    Text,
    Code,
    Web,
    Correctness,
    Design,
    Integrity,
    Performance,
}

impl Topic {
    pub const ALL: [Self; 10] = [
        Self::Ui,
        Self::Backend,
        Self::Data,
        Self::Text,
        Self::Code,
        Self::Web,
        Self::Correctness,
        Self::Design,
        Self::Integrity,
        Self::Performance,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ui => "ui",
            Self::Backend => "backend",
            Self::Data => "data",
            Self::Text => "text",
            Self::Code => "code",
            Self::Web => "web",
            Self::Correctness => "correctness",
            Self::Design => "design",
            Self::Integrity => "integrity",
            Self::Performance => "performance",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == word)
    }
}

/// The topics a seat is rated by, in tie order; none for a seat rated by one bare number.
pub fn topics(seat: &str) -> &'static [Topic] {
    match seat {
        "builder" => &[Topic::Ui, Topic::Backend, Topic::Data, Topic::Text],
        "researcher" => &[Topic::Code, Topic::Web],
        "reviewer" => &[Topic::Correctness, Topic::Design, Topic::Integrity, Topic::Performance],
        _ => &[],
    }
}

/// The seats the score table rates.
pub const SEATS: [&str; 6] = ["foreman", "review-foreman", "baseline", "builder", "researcher", "reviewer"];

/// A seat's difficulty: one bare rating, or one for each topic its task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Difficulty {
    Bare(Rating),
    Topics(BTreeMap<Topic, Rating>),
}

impl Difficulty {
    /// Reads `3.5`, or `backend=4.3,text=2.5` in any seat's topics.
    pub fn parse(words: &str) -> Result<Self, String> {
        let words = words.trim();
        if !words.contains('=') {
            return Rating::parse(words).map(Self::Bare);
        }
        let mut out = BTreeMap::new();
        for part in words.split(',') {
            let (topic, rating) = part.split_once('=').ok_or_else(|| format!("`{part}` names no topic"))?;
            let t = Topic::parse(topic.trim()).ok_or_else(|| format!("`{}` isn't a topic", topic.trim()))?;
            if out.insert(t, Rating::parse(rating.trim())?).is_some() {
                return Err(format!("`{}` is rated twice", t.as_str()));
            }
        }
        Ok(Self::Topics(out))
    }

    /// Reads a difficulty for `seat`: one bare rating for a seat without topics, else its own topics alone.
    pub fn for_seat(seat: &str, words: &str) -> Result<Self, String> {
        let own = topics(seat);
        let d = Self::parse(words).map_err(|e| format!("{e}. {}", form(seat)))?;
        let wrong = match &d {
            Self::Bare(_) if !own.is_empty() => Some(format!("`{seat}` is rated per topic")),
            Self::Topics(_) if own.is_empty() => Some(format!("`{seat}` takes one rating")),
            Self::Topics(m) => {
                m.keys().find(|t| !own.contains(t)).map(|t| format!("`{}` isn't a {seat} topic", t.as_str()))
            }
            Self::Bare(_) => None,
        };
        wrong.map_or(Ok(d), |w| Err(format!("{w}. {}", form(seat))))
    }

    /// The topic that decides the choice: each topic capped first, the highest capped deciding, ties to the earlier.
    pub fn deciding(&self, seat: &str, scores: &Scores) -> Option<Deciding> {
        let capped = |topic: Option<Topic>, given: Rating| Deciding {
            topic,
            given,
            capped: scores.cap(seat, topic).map_or(given, |cap| given.min(cap)),
        };
        match self {
            Self::Bare(r) => Some(capped(None, *r)),
            Self::Topics(m) => m.iter().map(|(t, r)| capped(Some(*t), *r)).fold(None, |best, d| match best {
                Some(b) if b.capped >= d.capped => Some(b),
                _ => Some(d),
            }),
        }
    }
}

// The valid forms, named in every refusal of a difficulty.
fn form(seat: &str) -> String {
    let own = topics(seat);
    if own.is_empty() {
        return format!("Write `--difficulty 3.5`: {RANGE}");
    }
    let example: Vec<String> =
        own.iter().take(2).zip(["4.3", "2.5"]).map(|(t, r)| format!("{}={r}", t.as_str())).collect();
    let names: Vec<&str> = own.iter().map(|t| t.as_str()).collect();
    format!("Write `--difficulty {}`, each of its topics ({}) {RANGE}", example.join(","), names.join(", "))
}

impl fmt::Display for Difficulty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bare(r) => write!(f, "{r}"),
            Self::Topics(m) => {
                let parts: Vec<String> = m.iter().map(|(t, r)| format!("{}={r}", t.as_str())).collect();
                f.write_str(&parts.join(","))
            }
        }
    }
}

impl From<Difficulty> for String {
    fn from(d: Difficulty) -> Self {
        d.to_string()
    }
}

impl TryFrom<String> for Difficulty {
    type Error = String;

    fn try_from(words: String) -> Result<Self, String> {
        Self::parse(&words)
    }
}

/// The topic that decides a choice, with its rating as given and as capped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deciding {
    pub topic: Option<Topic>,
    pub given: Rating,
    pub capped: Rating,
}

/// A seat started at a fixed difficulty, rated by nobody.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unrated {
    Pulse,
    DeepSweep,
    Dream,
    PrReview,
}

impl Unrated {
    pub const ALL: [Self; 4] = [Self::Pulse, Self::DeepSweep, Self::Dream, Self::PrReview];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pulse => "pulse",
            Self::DeepSweep => "deep-sweep",
            Self::Dream => "dream",
            Self::PrReview => "pr-review",
        }
    }
}

/// A score row's key: the seat, its topic, and the pair it scores. An install's row can later replace one by its key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub seat: String,
    pub topic: Option<Topic>,
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
}

/// A pair's score for a seat and topic: its Elo, its API dollars per task, and its place in the file, earlier winning
/// ties; with this install's matches of it and the Elo Mork shipped it with, none when no shipped row scores it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub index: usize,
    pub elo: f64,
    pub price: f64,
    pub matches: u32,
    pub shipped: Option<f64>,
}

/// The score table the engine chooses from: demand per step, caps, fixed difficulties and the rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scores {
    demand: BTreeMap<String, [f64; 5]>,
    caps: BTreeMap<String, Rating>,
    fixed: BTreeMap<Unrated, Rating>,
    rows: BTreeMap<Key, Row>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    demand: BTreeMap<String, Vec<f64>>,
    #[serde(default)]
    caps: BTreeMap<String, Rating>,
    fixed: BTreeMap<String, Rating>,
    scores: Vec<FileRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRow {
    seat: String,
    cli: Cli,
    model: String,
    effort: Effort,
    elo: f64,
    price: f64,
}

// A seat key's seat and topic: `foreman`, or `builder.ui`.
fn seat_key(key: &str) -> Result<(String, Option<Topic>), String> {
    let (seat, topic) = key.split_once('.').map_or((key, None), |(s, t)| (s, Some(t)));
    let bad = || format!("`{key}` isn't a seat key: a seat, with its topic when it is rated per topic");
    if !SEATS.contains(&seat) {
        return Err(bad());
    }
    let topic = topic.map(|t| Topic::parse(t).ok_or_else(bad)).transpose()?;
    if topic.is_some_and(|t| !topics(seat).contains(&t)) || topic.is_none() != topics(seat).is_empty() {
        return Err(bad());
    }
    Ok((seat.to_owned(), topic))
}

fn key_of(seat: &str, topic: Option<Topic>) -> String {
    topic.map_or_else(|| seat.to_owned(), |t| format!("{seat}.{}", t.as_str()))
}

impl Scores {
    /// Reads the table's JSON, refusing a malformed key, a missing default demand or fixed kind, and a repeated row.
    pub fn parse(json: &str) -> Result<Self, String> {
        let file: File = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let mut s = Self::default();
        for (key, d) in file.demand {
            if key != "default" {
                seat_key(&key)?;
            }
            let d: [f64; 5] =
                d.try_into().map_err(|d: Vec<f64>| format!("demand `{key}` has {} values, not 5", d.len()))?;
            if d.iter().any(|x| !x.is_finite() || *x < 0.0) {
                return Err(format!("demand `{key}` holds a value that is no number from 0"));
            }
            s.demand.insert(key, d);
        }
        if !s.demand.contains_key("default") {
            return Err("demand has no `default`: five values, steps 1 to 5".into());
        }
        for (key, cap) in file.caps {
            seat_key(&key)?;
            s.caps.insert(key, cap);
        }
        s.fixed = fixed(&file.fixed)?;
        for (index, row) in file.scores.into_iter().enumerate() {
            s.add(index, row)?;
        }
        Ok(s)
    }

    fn add(&mut self, index: usize, row: FileRow) -> Result<(), String> {
        let (seat, topic) = seat_key(&row.seat)?;
        let name = format!("{} {} {} {}", row.seat, row.cli.as_str(), row.model, row.effort.as_str());
        if !row.elo.is_finite() || !row.price.is_finite() || row.price < 0.0 {
            return Err(format!("score {index}, {name}: its elo and price must be numbers, its price from 0"));
        }
        let key = Key { seat, topic, cli: row.cli, model: row.model, effort: row.effort };
        if self.rows.contains_key(&key) {
            return Err(format!("score {index} repeats {name}"));
        }
        self.rows.insert(key, Row { index, elo: row.elo, price: row.price, matches: 0, shipped: Some(row.elo) });
        Ok(())
    }

    /// The rows of a seat and topic.
    pub fn rows(&self, seat: &str, topic: Option<Topic>) -> impl Iterator<Item = (&Key, &Row)> {
        self.rows.iter().filter(move |(k, _)| k.seat == seat && k.topic == topic)
    }

    /// The row of a key, if the table scores it.
    pub fn row(&self, key: &Key) -> Option<&Row> {
        self.rows.get(key)
    }

    /// This table with an install's own rows laid over it by key: each replaces its shipped row's Elo, price and
    /// matches, file order kept; an own row whose shipped row this table lacks follows the shipped rows, in turn.
    pub fn overlay<'a>(&self, own: impl IntoIterator<Item = &'a crate::arena::Score>) -> Self {
        let mut laid = self.clone();
        let mut next = self.rows.values().map(|r| r.index + 1).max().unwrap_or(0);
        for score in own {
            let row = laid.rows.entry(score.key()).or_insert_with(|| {
                next += 1;
                Row { index: next - 1, elo: score.elo, price: score.price, matches: score.matches, shipped: None }
            });
            (row.elo, row.price, row.matches) = (score.elo, score.price, score.matches);
        }
        laid
    }

    /// A seat and topic's cap, if it has one.
    pub fn cap(&self, seat: &str, topic: Option<Topic>) -> Option<Rating> {
        self.caps.get(&key_of(seat, topic)).copied()
    }

    /// A fixed difficulty; none only in a table without them.
    pub fn fixed(&self, kind: Unrated) -> Option<Rating> {
        self.fixed.get(&kind).copied()
    }

    /// Elo a dollar must buy at `r`: its step's value, slid toward the next step's by its decimal; step 5 its own.
    pub fn demand(&self, seat: &str, topic: Option<Topic>, r: Rating) -> f64 {
        let Some(d) = self.demand.get(&key_of(seat, topic)).or_else(|| self.demand.get("default")) else { return 0.0 };
        let step = usize::from(r.step());
        let (Some(at), next) = (d.get(step.saturating_sub(1)), d.get(step)) else { return 0.0 };
        next.filter(|_| step < 5).map_or(*at, |next| at + r.lean() * (next - at))
    }
}

fn fixed(given: &BTreeMap<String, Rating>) -> Result<BTreeMap<Unrated, Rating>, String> {
    let known: BTreeSet<&str> = Unrated::ALL.iter().map(|k| k.as_str()).collect();
    if let Some(k) = given.keys().find(|k| !known.contains(k.as_str())) {
        return Err(format!("`fixed` has `{k}`: its kinds are pulse, deep-sweep, dream and pr-review"));
    }
    Unrated::ALL
        .into_iter()
        .map(|k| given.get(k.as_str()).map(|r| (k, *r)).ok_or_else(|| format!("`fixed` lacks `{}`", k.as_str())))
        .collect()
}
