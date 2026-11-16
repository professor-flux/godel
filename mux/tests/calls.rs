//! The core's description: five calls, none of which carries terminal bytes.

use mux::{describe, topic};
use serde_json::json;
use wire::{Id, Name, Path, Request, Segment, Topic};

#[test]
fn describe_names_the_five_calls() {
    let d = describe();
    let names: Vec<_> = d.calls().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["view", "watch", "open", "close", "arrange"]);
    let streams: Vec<_> = d.calls().iter().filter(|c| c.is_stream()).collect();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].name, "watch");
    for call in d.calls() {
        let params: Vec<_> = call.params.iter().map(|p| p.name.as_str()).collect();
        let want: &[&str] = match call.name.as_str() {
            "open" | "close" => &["name", "tab"],
            "arrange" => &["name", "tab", "arrangement"],
            _ => &["name"],
        };
        assert_eq!(params, want, "{}", call.name);
    }
}

#[test]
fn an_arrangement_passes_describe() {
    let params = json!({
        "caller": "/",
        "name": "main",
        "tab": "/s",
        "arrangement": {
            "tiled": {"Across": [
                [1, {"Pane": "/s/a"}],
                [2, {"Down": [[1, {"Pane": "/s/b"}], [1, {"Pane": "/s/c"}]]}]
            ]},
            "floating": [{"path": "/s/d", "row": 1, "col": 2, "rows": 3, "cols": 4}],
            "hidden": ["/s/e"]
        }
    });
    let request = Request {
        id: Id::Number(1),
        method: "arrange".into(),
        params: params.as_object().expect("an object").clone(),
    };
    describe().check(request).expect("passes");
}

#[test]
fn topic_is_a_root_topic() {
    let name = Segment::new("main").expect("a segment");
    let want = Topic::new(Path::root(), Name::parse("mux-main").expect("a name"));
    assert_eq!(topic(&name), want);
}

#[test]
fn no_mux_call_carries_bytes() {
    let text = serde_json::to_string(&describe()).expect("JSON");
    assert!(!text.contains("\"Bytes\""));
    assert!(!text.contains("bytes, as base64 chunks"));
}
