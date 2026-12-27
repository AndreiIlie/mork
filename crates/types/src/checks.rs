//! A project's `checks` setting, plain or table-shaped, and what a passed run of them is good for.

use serde::de::value::MapAccessDeserializer;
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ids::Sha;

/// `checks`: a shell command run exactly as written, or the older table whose command takes `--base` and `--json`,
/// writes a report and comes from a checks folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checks {
    Plain(String),
    Legacy { command: String, folder: String },
}

impl Checks {
    pub fn command(&self) -> &str {
        match self {
            Self::Plain(command) | Self::Legacy { command, .. } => command,
        }
    }

    /// The checks folder; none for a plain command, which has none.
    pub fn folder(&self) -> Option<&str> {
        match self {
            Self::Plain(_) => None,
            Self::Legacy { folder, .. } => Some(folder),
        }
    }

    pub fn is_plain(&self) -> bool {
        matches!(self, Self::Plain(_))
    }

    /// What a run of them made now is credited to, before its folder's commit or its image is known.
    pub fn by(&self) -> ChecksBy {
        ChecksBy {
            plain: self.is_plain(),
            command: self.command().to_owned(),
            folder: self.folder().map(str::to_owned),
            folder_commit: None,
            image: None,
        }
    }
}

#[derive(Serialize)]
struct Table {
    command: String,
    folder: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadTable {
    command: PlainString,
    folder: PlainString,
}

const EXPECTED_STRING: &str = "expected a string";

struct PlainString(String);

impl<'de> Deserialize<'de> for PlainString {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(ReadString).map(Self)
    }
}

struct ReadString;

// Serde's default String error echoes rejected scalars, which may hold secrets.
impl<'de> Visitor<'de> for ReadString {
    type Value = String;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<String, E> {
        Ok(v.to_owned())
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<String, E> {
        Err(E::custom(EXPECTED_STRING))
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<String, E> {
        Err(E::custom(EXPECTED_STRING))
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<String, E> {
        Err(E::custom(EXPECTED_STRING))
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<String, E> {
        Err(E::custom(EXPECTED_STRING))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _: A) -> Result<String, A::Error> {
        Err(A::Error::custom(EXPECTED_STRING))
    }

    fn visit_map<A: MapAccess<'de>>(self, _: A) -> Result<String, A::Error> {
        Err(A::Error::custom(EXPECTED_STRING))
    }
}

impl Serialize for Checks {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Plain(command) => s.serialize_str(command),
            Self::Legacy { command, folder } => Table { command: command.clone(), folder: folder.clone() }.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Checks {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Read)
    }
}

const EXPECTED: &str = "`checks` must be a shell command, or a table of `command` and `folder`";

struct Read;

// Serde's own type errors quote the value, which may hold a secret: each wrong type gets the fixed words.
impl<'de> Visitor<'de> for Read {
    type Value = Checks;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a shell command, or a table of `command` and `folder`")
    }

    fn visit_str<E: Error>(self, v: &str) -> Result<Checks, E> {
        Ok(Checks::Plain(v.to_owned()))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Checks, A::Error> {
        let ReadTable { command, folder } = ReadTable::deserialize(MapAccessDeserializer::new(map))?;
        Ok(Checks::Legacy { command: command.0, folder: folder.0 })
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<Checks, E> {
        Err(E::custom(EXPECTED))
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<Checks, E> {
        Err(E::custom(EXPECTED))
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<Checks, E> {
        Err(E::custom(EXPECTED))
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<Checks, E> {
        Err(E::custom(EXPECTED))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _: A) -> Result<Checks, A::Error> {
        Err(A::Error::custom(EXPECTED))
    }
}

/// What a run of the checks was made with, as it was launched: two runs count for each other only when these are equal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksBy {
    pub plain: bool,
    pub command: String,
    /// The older form's folder, and the commit it was at for a run on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_commit: Option<String>,
    /// The ID of the image its container was made from; none for a run on the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

/// The checks passed on `commit` against `base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckPass {
    pub commit: Sha,
    pub base: Sha,
    pub by: ChecksBy,
}
