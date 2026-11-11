//! The description is the contract: a request is served only as its call's
//! `Describe` says, and a command line and the agent tools built from it accept
//! exactly the calls and fields it describes.

use serde_json::{Map, Value, json};
use wire::{
    Build, BuildAnswer, Call, Describe, Fault, Id, Invocation, Kind, Parts, Path, Request, Words,
};

fn hub() -> Describe {
    Describe::new(vec![
        Call::new("publish", "Publishes a value to a topic.")
            .param::<Path>("topic", "the topic")
            .param::<Value>("value", "any JSON")
            .optional::<u32>("ttl", "seconds it lives")
            .returns::<u64>(),
        Call::new("subscribe", "Streams a topic's values.")
            .param::<Path>("topic", "the topic")
            .streams::<Value>(),
    ])
    .expect("a description")
}

fn parts() -> Parts {
    Parts::new(vec![("hub".into(), hub())]).expect("parts")
}

fn words(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_owned).collect()
}

fn params(pairs: Value) -> Map<String, Value> {
    pairs.as_object().expect("an object").clone()
}

fn request(method: &str, p: Value) -> Request {
    Request {
        id: Id::Number(1),
        method: method.into(),
        params: params(p),
    }
}

#[test]
fn a_description_never_takes_caller() {
    let with = |name: &str| Describe::new(vec![Call::new("c", "h").param::<u8>(name, "h")]);
    assert!(with("caller").is_err());
    assert!(with("help").is_err());
    assert!(with("json").is_err());
    assert!(with("x").is_ok());
    assert!(Describe::new(vec![Call::new("build", "h")]).is_err());
    let after = Call::new("c", "h")
        .optional::<u8>("a", "h")
        .param::<u8>("b", "h");
    assert!(
        Describe::new(vec![after]).is_err(),
        "required after optional"
    );
    assert!(Describe::new(vec![Call::new("c", "h"), Call::new("c", "h")]).is_err());
    let twice = Call::new("c", "h")
        .param::<u8>("x", "h")
        .optional::<u8>("x", "h");
    assert!(Describe::new(vec![twice]).is_err());
    let json = serde_json::to_value(hub()).expect("encodes");
    assert!(!json.to_string().contains("\"caller\""), "{json}");
    assert_eq!(
        serde_json::from_value::<Describe>(json).expect("decodes"),
        hub()
    );
}

#[test]
fn a_request_is_served_only_as_described() {
    let hub = hub();
    let ok = hub
        .check(request(
            "publish",
            json!({"caller": "/a", "topic": "/a/t", "value": 1}),
        ))
        .expect("ok");
    assert_eq!(ok.call.name, "publish");
    assert_eq!(ok.caller, Path::parse("/a").expect("a path"));
    assert_eq!(ok.params, params(json!({"topic": "/a/t", "value": 1})));

    let kind = |r| match hub.check(r) {
        Err(Fault::Malformed(kind, _)) => kind,
        other => panic!("{other:?}"),
    };
    assert_eq!(kind(request("nope", json!({"caller": "/"}))), Kind::Unknown);
    assert_eq!(
        kind(request("build", json!({"caller": "/", "build": "x"}))),
        Kind::Unknown
    );
    for bad in [
        json!({"topic": "/t", "value": 1}),
        json!({"caller": "a", "topic": "/t", "value": 1}),
        json!({"caller": "/", "value": 1}),
        json!({"caller": "/", "topic": "t", "value": 1}),
        json!({"caller": "/", "topic": "/t", "value": 1, "ttl": "x"}),
        json!({"caller": "/", "topic": "/t", "value": 1, "extra": 1}),
    ] {
        assert_eq!(
            kind(request("publish", bad.clone())),
            Kind::BadParams,
            "{bad}"
        );
    }
}

#[test]
fn builds_answer_matched_or_mismatch() {
    let ours = Build("1.0+abc".into());
    assert_eq!(
        ours.answer(&Build("1.0+abc".into())),
        BuildAnswer::Matched(ours.clone())
    );
    assert_eq!(
        ours.answer(&Build("2".into())),
        BuildAnswer::Mismatch(ours.clone())
    );
    let req = ours.request(Id::Number(0), &Path::root());
    assert_eq!(req.method, "build");
    assert_eq!(
        Value::Object(req.params),
        json!({"caller": "/", "build": "1.0+abc"})
    );
    assert_eq!(
        serde_json::to_value(BuildAnswer::Mismatch(ours)).expect("encodes"),
        json!({"Mismatch": "1.0+abc"})
    );
}

fn call(line: &str) -> Invocation {
    match parts().read(&words(line)) {
        Ok(Words::Call(invocation)) => invocation,
        other => panic!("{line}: {other:?}"),
    }
}

fn usage(line: &str) -> bool {
    parts().read(&words(line)).is_err()
}

#[test]
fn command_line_matches_describe() {
    let publish = call("hub publish /a/t {\"x\":1}");
    assert_eq!(
        (publish.part.as_str(), publish.method.as_str(), publish.json),
        ("hub", "publish", false)
    );
    assert_eq!(
        publish.params,
        params(json!({"topic": "/a/t", "value": {"x": 1}}))
    );
    let with_ttl = call("hub publish /a/t 1 --ttl 5 --json");
    assert_eq!(
        with_ttl.params,
        params(json!({"topic": "/a/t", "value": 1, "ttl": 5}))
    );
    assert!(with_ttl.json);
    // Text is taken as written; any other value is JSON text.
    assert_eq!(call("hub publish /t \"x\"").params["value"], json!("x"));

    for bad in [
        "nope publish /t 1",
        "hub nope",
        "hub publish /t",
        "hub publish /t 1 2",
        "hub publish /t 1 --ttl",
        "hub publish /t 1 --ttl x",
        "hub publish /t 1 --nope 1",
        "hub publish /t 1 --caller /",
        "hub publish /t 1 --topic /u",
        "hub publish /t not-json",
    ] {
        assert!(usage(bad), "{bad} was accepted");
    }

    // The request a command line builds is the one the daemon serves.
    let caller = Path::parse("/w").expect("a path");
    let hub = hub();
    let served = hub
        .check(with_ttl.request(Id::Number(3), &caller))
        .expect("served");
    assert_eq!((served.caller, served.params), (caller, with_ttl.params));
}

#[test]
fn help_needs_no_daemon_at_every_level() {
    let help = |line: &str| match parts().read(&words(line)) {
        Ok(Words::Help(text)) => text,
        other => panic!("{line}: {other:?}"),
    };
    let top = help("--help");
    assert!(top.contains("hub"), "{top}");
    let part = help("hub --help");
    assert!(
        part.contains("publish") && part.contains("Streams a topic's values."),
        "{part}"
    );
    let one = help("hub publish --help");
    assert!(
        one.contains("godel hub publish <topic> <value> [--ttl <ttl>]"),
        "{one}"
    );
    assert!(one.contains("seconds it lives"), "{one}");
    assert!(!one.contains("caller"), "{one}");
    assert_eq!(help("hub publish /t --help"), one);
}

/// The top and part levels of help show a call taking its params as words,
/// a value each, never as one object of params, so no reader types a JSON
/// object where a call takes a name.
#[test]
fn help_says_a_call_takes_words() {
    let help = |line: &str| match parts().read(&words(line)) {
        Ok(Words::Help(text)) => text,
        other => panic!("{line}: {other:?}"),
    };
    for (line, start) in [
        (
            "--help",
            "usage: godel <part> <call> [<value>...] [--<name> <value>...] [--json]",
        ),
        (
            "hub --help",
            "usage: godel hub <call> [<value>...] [--<name> <value>...] [--json]",
        ),
    ] {
        let text = help(line);
        assert!(text.starts_with(start), "{text}");
        assert!(!text.contains("[params]"), "{text}");
        assert!(text.contains("one word"), "{text}");
        assert!(text.contains("text as written"), "{text}");
    }
}

#[test]
fn tools_match_describe() {
    let parts = parts();
    let tools = parts.tools();
    let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["godel", "godel_help"]);
    for tool in &tools {
        assert!(!tool.input_schema.to_string().contains("caller"));
        assert!(
            tool.description.contains("hub publish"),
            "{}",
            tool.description
        );
    }
    // `godel` takes the command line's words and builds the same call.
    let line = "hub publish /a/t 1 --ttl 5";
    let input = json!({"args": words(line)});
    assert_eq!(
        parts.read_tool("godel", &input).expect("a call"),
        parts.read(&words(line)).expect("a call")
    );
    // `godel_help` gives the command line's help for a path into the calls.
    let help = parts
        .read_tool("godel_help", &json!({"path": "hub publish"}))
        .expect("help");
    assert_eq!(
        help,
        parts.read(&words("hub publish --help")).expect("help")
    );
    assert!(
        parts
            .read_tool(
                "godel",
                &json!({"args": words("hub publish /t 1 --caller /")})
            )
            .is_err()
    );
    assert!(parts.read_tool("godel", &json!({"args": "hub"})).is_err());
    assert!(parts.read_tool("other", &json!({})).is_err());
}
