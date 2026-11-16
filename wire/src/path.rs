//! A place in the workspace tree. `Segment::new` is the only way to make a
//! segment, so a `Path` holds nothing that is not one.

use std::fmt;

/// A non-empty name with no `/` or NUL that is not `.` or `..`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Segment(String);

/// Text that is not a path, a segment or a topic name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadPath {
    /// The text, which is not one.
    #[error("not a path: {0:?}")]
    Text(String),
    /// A topic name written as a path, which a name never is.
    #[error(
        r#"a topic name has no leading "/": give the name and its owner, as in "report --owner /a/b""#
    )]
    LeadingSlash,
}

impl Segment {
    /// The segment `name`, or `BadPath` if it is not one.
    pub fn new(name: impl Into<String>) -> Result<Segment, BadPath> {
        let name = name.into();
        if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\0']) {
            Err(BadPath::Text(name))
        } else {
            Ok(Segment(name))
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A place in the workspace tree; `/` is the root, with no segments. On the
/// wire it is the string `/` or `/a/b`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path(Vec<Segment>);

impl Path {
    /// `/`, the root.
    pub fn root() -> Path {
        Path(Vec::new())
    }

    /// The path of these segments, or `BadPath` if one is not a segment.
    pub fn new<I, S>(segments: I) -> Result<Path, BadPath>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        segments
            .into_iter()
            .map(Segment::new)
            .collect::<Result<_, _>>()
            .map(Path)
    }

    /// The path written as `/a/b`, `/` for the root.
    pub fn parse(text: &str) -> Result<Path, BadPath> {
        match text.strip_prefix('/') {
            Some("") => Ok(Path::root()),
            Some(rest) => Path::new(rest.split('/')).map_err(|_| BadPath::Text(text.to_owned())),
            None => Err(BadPath::Text(text.to_owned())),
        }
    }

    /// This path with `segment` added.
    pub fn child(&self, segment: Segment) -> Path {
        let mut segments = self.0.clone();
        segments.push(segment);
        Path(segments)
    }

    /// This path without its last segment; the root's parent is the root.
    pub fn parent(&self) -> Path {
        let mut segments = self.0.clone();
        segments.pop();
        Path(segments)
    }

    /// The segments, from the root.
    pub fn segments(&self) -> &[Segment] {
        &self.0
    }

    /// Whether this is the root.
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether this path is `other` or below it, by whole segments.
    pub fn is_at_or_below(&self, other: &Path) -> bool {
        self.0.starts_with(&other.0)
    }

    /// Whether this path is strictly below `other`.
    pub fn is_below(&self, other: &Path) -> bool {
        self.0.len() > other.0.len() && self.is_at_or_below(other)
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("/");
        }
        for segment in &self.0 {
            write!(f, "/{segment}")?;
        }
        Ok(())
    }
}

impl serde::Serialize for Path {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Path {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Path, D::Error> {
        let text = String::deserialize(d)?;
        Path::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// A segment as a regular expression: anything but `/` and NUL, not `.` or `..`.
pub(crate) const SEGMENT: &str = r"([^/.\x00][^/\x00]*|\.[^/.\x00][^/\x00]*|\.\.[^/\x00]+)";

impl schemars::JsonSchema for Path {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Path".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "a place in the workspace tree, `/` or `/a/b`",
            "pattern": format!("^/$|^(/{SEGMENT})+$"),
        })
    }
}
