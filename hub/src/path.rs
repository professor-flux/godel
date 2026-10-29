//! A place in the workspace tree.

use std::fmt;

/// A place in the workspace tree, as segments; `/` is the root.
///
/// A segment is a non-empty name with no `/` or NUL that is not `.` or `..`;
/// [`Path::parse`] and [`Path::child`] refuse anything else, and every other
/// way to make a path keeps segments it already has, so no other path exists.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path(Vec<String>);

/// A string that is not a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a path: {0:?}")]
pub struct BadPath(pub String);

impl Path {
    /// The root, `/`.
    pub fn root() -> Path {
        Path(Vec::new())
    }

    /// Reads `/` or `/a/b`: a leading `/`, then segments joined by `/`.
    pub fn parse(s: &str) -> Result<Path, BadPath> {
        let bad = || BadPath(s.to_owned());
        let rest = s.strip_prefix('/').ok_or_else(bad)?;
        if rest.is_empty() {
            return Ok(Path::root());
        }
        let segments = rest.split('/').map(str::to_owned).collect::<Vec<_>>();
        if segments.iter().all(|seg| is_segment(seg)) {
            Ok(Path(segments))
        } else {
            Err(bad())
        }
    }

    /// This path with one more segment.
    pub fn child(&self, segment: &str) -> Result<Path, BadPath> {
        if !is_segment(segment) {
            return Err(BadPath(segment.to_owned()));
        }
        let mut segments = self.0.clone();
        segments.push(segment.to_owned());
        Ok(Path(segments))
    }

    /// The segments, root first.
    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// This path without its last segment; the root's parent is the root.
    pub fn parent(&self) -> Path {
        let mut segments = self.0.clone();
        segments.pop();
        Path(segments)
    }

    /// Whether this path is `other` or below it, by whole segments.
    pub fn is_at_or_below(&self, other: &Path) -> bool {
        self.0.starts_with(&other.0)
    }

    /// Whether this path is strictly below `other`, by whole segments.
    pub fn is_below(&self, other: &Path) -> bool {
        self.0.len() > other.0.len() && self.is_at_or_below(other)
    }
}

fn is_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\0'])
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

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Path {
        Path::parse(s).unwrap()
    }

    #[test]
    fn parse_round_trips() {
        for s in ["/", "/a", "/a/b", "/a b/%_/..."] {
            assert_eq!(p(s).to_string(), s);
        }
    }

    #[test]
    fn only_segments_make_a_path() {
        for s in ["", "a", "a/b", "//", "/a/", "/a//b", "/.", "/a/..", "/a\0b"] {
            assert!(Path::parse(s).is_err(), "{s:?} parsed");
        }
        for seg in ["", ".", "..", "a/b", "a\0"] {
            assert!(Path::root().child(seg).is_err(), "{seg:?} accepted");
        }
    }

    #[test]
    fn parent_drops_the_last_segment() {
        assert_eq!(p("/a/b").parent(), p("/a"));
        assert_eq!(p("/a").parent(), Path::root());
        assert_eq!(Path::root().parent(), Path::root());
    }

    #[test]
    fn paths_compare_by_whole_segments() {
        assert!(p("/a/b").is_at_or_below(&p("/a/b")));
        assert!(p("/a/b/c").is_at_or_below(&p("/a/b")));
        assert!(!p("/a/bc").is_at_or_below(&p("/a/b")));
        assert!(p("/a").is_at_or_below(&Path::root()));
        assert!(!p("/a/b").is_below(&p("/a/b")));
        assert!(p("/a/b/c").is_below(&p("/a/b")));
        assert!(!p("/a/bc").is_below(&p("/a/b")));
    }
}
