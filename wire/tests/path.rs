//! One path rule: a path parses only as the system design says, prints as it
//! parsed, and compares by whole segments.

use proptest::prelude::*;
use wire::{Path, Segment};

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn is_segment(s: &str) -> bool {
    !matches!(s, "" | "." | "..") && !s.contains(['/', '\0'])
}

fn segment() -> impl Strategy<Value = String> {
    "[a-z.\\- %\u{0}/]{0,4}"
}

#[test]
fn only_segments_make_a_path() {
    for bad in ["", "a", "a/b", "//", "/a/", "/a//b", "/.", "/a/..", "/a\0b"] {
        assert!(Path::parse(bad).is_err(), "{bad:?} parsed");
    }
    for bad in ["", ".", "..", "a/b", "a\0"] {
        assert!(Segment::new(bad).is_err(), "{bad:?} accepted");
        assert!(Path::new(["ok", bad]).is_err(), "{bad:?} accepted");
    }
    for bad in [r#""a""#, r#""/a/""#, r#""/.."#, r#"["a"]"#, "7"] {
        assert!(serde_json::from_str::<Path>(bad).is_err(), "{bad} decoded");
    }
}

proptest! {
    #[test]
    fn a_segment_is_exactly_the_rule(s in segment()) {
        prop_assert_eq!(Segment::new(s.clone()).is_ok(), is_segment(&s));
    }

    #[test]
    fn a_path_is_exactly_segments(segs in prop::collection::vec(segment(), 0..4)) {
        let text = format!("/{}", segs.join("/"));
        let rest = &text[1..];
        let ok = rest.is_empty() || rest.split('/').all(is_segment);
        prop_assert_eq!(Path::parse(&text).is_ok(), ok, "{:?}", text);
    }

    #[test]
    fn parse_round_trips(segs in prop::collection::vec("[a-z.\\- %]{1,4}", 0..4)) {
        prop_assume!(segs.iter().all(|s| is_segment(s)));
        let path = Path::new(segs.clone()).expect("segments");
        let text = path.to_string();
        prop_assert_eq!(Path::parse(&text).expect("prints a path"), path.clone());
        let json = serde_json::to_string(&path).expect("encodes");
        prop_assert_eq!(&json, &serde_json::to_string(&text).expect("a string"));
        prop_assert_eq!(serde_json::from_str::<Path>(&json).expect("decodes"), path);
    }

    #[test]
    fn the_schema_pattern_is_the_rule(segs in prop::collection::vec(segment(), 0..4)) {
        let text = format!("/{}", segs.join("/"));
        let schema = serde_json::to_value(schemars::schema_for!(Path)).expect("schema");
        let valid = jsonschema::is_valid(&schema, &serde_json::Value::String(text.clone()));
        prop_assert_eq!(valid, Path::parse(&text).is_ok(), "{:?}", text);
    }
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
    assert!(p("/a").is_below(&Path::root()));
}

#[test]
fn parent_drops_the_last_segment() {
    assert_eq!(p("/a/b").parent(), p("/a"));
    assert_eq!(p("/a").parent(), Path::root());
    assert_eq!(Path::root().parent(), Path::root());
    assert_eq!(Path::root().child(Segment::new("a").expect("a")), p("/a"));
}
