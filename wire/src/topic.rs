//! A hub topic: an owner in the workspace tree and a name under it.
//! `Name::new` and `Name::parse` are the only ways to make a name, so a `Name`
//! holds one segment or more and nothing that is not one.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::path::{BadPath, Path, SEGMENT, Segment};

/// A topic's key, such as `report` or `memory/x`: one segment or more. On the
/// wire it is the string `a` or `a/b`, with no leading `/`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(Vec<Segment>);

impl Name {
    /// The name of these segments, or `BadPath` if there are none or one is
    /// not a segment.
    pub fn new<I, S>(segments: I) -> Result<Name, BadPath>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let segments: Vec<Segment> = segments
            .into_iter()
            .map(Segment::new)
            .collect::<Result<_, _>>()?;
        if segments.is_empty() {
            return Err(BadPath::Text(String::new()));
        }
        Ok(Name(segments))
    }

    /// The name written as `a` or `a/b`.
    pub fn parse(text: &str) -> Result<Name, BadPath> {
        if text.starts_with('/') {
            return Err(BadPath::LeadingSlash);
        }
        Name::new(text.split('/')).map_err(|_| BadPath::Text(text.to_owned()))
    }

    /// The segments, in order.
    pub fn segments(&self) -> &[Segment] {
        &self.0
    }

    /// Whether this name is `other` or below it, by whole segments.
    pub fn is_at_or_below(&self, other: &Name) -> bool {
        self.0.starts_with(&other.0)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, segment) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("/")?;
            }
            write!(f, "{segment}")?;
        }
        Ok(())
    }
}

impl serde::Serialize for Name {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Name {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Name, D::Error> {
        let text = String::deserialize(d)?;
        Name::parse(&text).map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for Name {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Name".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "a topic's name, `a` or `a/b`, with no leading `/`",
            "pattern": format!("^{SEGMENT}(/{SEGMENT})*$"),
        })
    }
}

/// A hub topic: the node that owns it and its name there. On the wire it is
/// `{"owner": "/a/b", "name": "memory/x"}`.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct Topic {
    /// The node whose topic it is.
    pub owner: Path,
    /// Its name under the owner.
    pub name: Name,
}

impl Topic {
    /// The topic `name` of `owner`.
    pub fn new(owner: Path, name: Name) -> Topic {
        Topic { owner, name }
    }
}

impl fmt::Display for Topic {
    /// `<owner>:<name>`, as `/a/b:memory/x`; for logs and errors only.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.owner, self.name)
    }
}
