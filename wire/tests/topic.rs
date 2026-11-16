//! One topic rule: a topic is an owner and a name; a name parses only as a
//! relative path of segments, prints as it parsed, and compares by whole
//! segments.

use wire::{Name, Path, Topic};

const GOOD: [&str; 5] = ["report", "memory/x", "a/b/c", ".a", "a/..b"];
const BAD: [&str; 8] = ["", "a//b", "a/", ".", "a/..", "x\0", "/a/report", "/"];

fn n(text: &str) -> Name {
    Name::parse(text).expect("a name")
}

#[test]
fn name_round_trips() {
    for text in GOOD {
        let name = n(text);
        assert_eq!(name.to_string(), text);
        let json = serde_json::to_string(&name).expect("encodes");
        assert_eq!(json, serde_json::to_string(text).expect("a string"));
        assert_eq!(serde_json::from_str::<Name>(&json).expect("decodes"), name);
    }
    assert_eq!(Name::new(["memory", "x"]).expect("segments"), n("memory/x"));
    let name = n("memory/x");
    let segments: Vec<&str> = name.segments().iter().map(|s| s.as_str()).collect();
    assert_eq!(segments, ["memory", "x"]);
}

#[test]
fn name_refuses() {
    for bad in BAD {
        assert!(Name::parse(bad).is_err(), "{bad:?} parsed");
        let json = serde_json::to_string(bad).expect("a string");
        assert!(
            serde_json::from_str::<Name>(&json).is_err(),
            "{bad:?} decoded"
        );
    }
    assert!(
        Name::new(Vec::<String>::new()).is_err(),
        "no segments made a name"
    );
    assert!(Name::new(["ok", ".."]).is_err());
    let message = Name::parse("/a/report")
        .expect_err("a leading /")
        .to_string();
    assert!(message.contains("report --owner /a/b"), "{message}");
}

#[test]
fn name_prefix_is_whole_segments() {
    assert!(n("memory/x").is_at_or_below(&n("memory")));
    assert!(n("memory").is_at_or_below(&n("memory")));
    assert!(!n("memory2/x").is_at_or_below(&n("memory")));
    assert!(!n("memory2").is_at_or_below(&n("memory")));
    assert!(!n("memory").is_at_or_below(&n("memory/x")));
}

#[test]
fn topic_json_shape() {
    let topic = Topic::new(Path::parse("/a/b").expect("a path"), n("memory/x"));
    let json = serde_json::to_string(&topic).expect("encodes");
    assert_eq!(json, r#"{"owner":"/a/b","name":"memory/x"}"#);
    assert_eq!(
        serde_json::from_str::<Topic>(&json).expect("decodes"),
        topic
    );
    assert_eq!(topic.to_string(), "/a/b:memory/x");
    assert_eq!(
        Topic::new(Path::root(), n("workspaces")).to_string(),
        "/:workspaces"
    );
    for bad in [
        r#"{"owner":"a","name":"x"}"#,
        r#"{"owner":"/a","name":"/x"}"#,
        r#"{"owner":"/a"}"#,
        r#""/a/x""#,
    ] {
        assert!(serde_json::from_str::<Topic>(bad).is_err(), "{bad} decoded");
    }
}

#[test]
fn topics_order_by_owner_then_name() {
    let t = |owner: &str, name: &str| Topic::new(Path::parse(owner).expect("a path"), n(name));
    assert!(t("/a", "z") < t("/b", "a"));
    assert!(t("/a", "a") < t("/a", "b"));
}

#[test]
fn name_schema_pattern_matches_parse() {
    let schema = serde_json::to_value(schemars::schema_for!(Name)).expect("schema");
    for text in GOOD.into_iter().chain(BAD) {
        let valid = jsonschema::is_valid(&schema, &serde_json::Value::String(text.to_owned()));
        assert_eq!(valid, Name::parse(text).is_ok(), "{text:?}");
    }
    let topic = serde_json::to_value(schemars::schema_for!(Topic)).expect("schema");
    let good = serde_json::json!({"owner": "/a/b", "name": "memory/x"});
    let bad = serde_json::json!({"owner": "/a/b", "name": "/memory/x"});
    assert!(jsonschema::is_valid(&topic, &good));
    assert!(!jsonschema::is_valid(&topic, &bad));
}
