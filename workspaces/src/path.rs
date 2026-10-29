//! Places in the workspace tree. `Segment::new` is the only way to make a
//! segment, so a `Path` holds nothing that is not one.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Refused;

/// A non-empty name with no `/` or NUL that is not `.` or `..`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Segment(String);

impl Segment {
    /// The segment `name`, or `BadPath` if it is not one.
    pub fn new(name: impl Into<String>) -> Result<Segment, Refused> {
        let name = name.into();
        if is_segment(&name) {
            Ok(Segment(name))
        } else {
            Err(Refused::BadPath)
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_segment(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\0'])
}

impl TryFrom<String> for Segment {
    type Error = Refused;

    fn try_from(name: String) -> Result<Segment, Refused> {
        Segment::new(name)
    }
}

impl From<Segment> for String {
    fn from(segment: Segment) -> String {
        segment.0
    }
}

/// A place in the workspace tree; `/` is the root, with no segments.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Path(Vec<Segment>);

impl Path {
    /// `/`, the root; the user's path.
    pub fn root() -> Path {
        Path(Vec::new())
    }

    /// The path of these segments, or `BadPath` if one is not a segment.
    pub fn new<I, S>(segments: I) -> Result<Path, Refused>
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
    pub fn parse(text: &str) -> Result<Path, Refused> {
        match text.strip_prefix('/') {
            Some("") => Ok(Path::root()),
            Some(rest) => Path::new(rest.split('/')),
            None => Err(Refused::BadPath),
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
            write!(f, "/{}", segment.0)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Path {
        Path::parse(text).unwrap()
    }

    #[test]
    fn compares_by_whole_segments() {
        assert!(!p("/a/bc").is_at_or_below(&p("/a/b")));
        assert!(p("/a/b/c").is_below(&p("/a/b")));
        assert!(p("/a/b").is_at_or_below(&p("/a/b")));
        assert!(!p("/a/b").is_below(&p("/a/b")));
        assert!(p("/a").is_below(&Path::root()));
    }

    #[test]
    fn parent_of_root_is_root() {
        assert_eq!(Path::root().parent(), Path::root());
        assert_eq!(p("/a/b").parent(), p("/a"));
    }

    #[test]
    fn displays_and_parses_back() {
        for text in ["/", "/a", "/a/b c/..."] {
            assert_eq!(p(text).to_string(), text);
        }
        assert_eq!(Path::parse("a"), Err(Refused::BadPath));
        assert_eq!(Path::parse("/a/"), Err(Refused::BadPath));
    }

    #[test]
    fn deserialising_checks_segments() {
        let bad: Result<Path, _> = serde_json::from_str(r#"["a", ".."]"#);
        assert!(bad.is_err());
        let good: Path = serde_json::from_str(r#"["a", "b"]"#).unwrap();
        assert_eq!(good, p("/a/b"));
    }
}
