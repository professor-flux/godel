//! The core's description: four calls, none of which carries terminal bytes.

use mux::{describe, topic};
use wire::{Path, Segment};

#[test]
fn describe_names_the_four_calls() {
    let d = describe();
    let names: Vec<_> = d.calls().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["view", "watch", "open", "close"]);
    let streams: Vec<_> = d.calls().iter().filter(|c| c.is_stream()).collect();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].name, "watch");
    for call in d.calls() {
        let params: Vec<_> = call.params.iter().map(|p| p.name.as_str()).collect();
        let want: &[&str] = match call.name.as_str() {
            "open" | "close" => &["name", "workspace"],
            _ => &["name"],
        };
        assert_eq!(params, want, "{}", call.name);
    }
}

#[test]
fn topic_is_one_segment() {
    let name = Segment::new("main").expect("a segment");
    assert_eq!(topic(&name), Path::parse("/mux-main").expect("a path"));
}

#[test]
fn no_mux_call_carries_bytes() {
    let text = serde_json::to_string(&describe()).expect("JSON");
    assert!(!text.contains("\"Bytes\""));
    assert!(!text.contains("bytes, as base64 chunks"));
}
