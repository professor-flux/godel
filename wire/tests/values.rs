//! Values round-trip: every shared shape, bytes of any size included, encodes
//! to the JSON the design shows and decodes back the same.

use proptest::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wire::{Bytes, Fault, Id, Kind, Message, Note, Reply, Request};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Code {
    Exit(i32),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum State {
    Running,
    Exited(Code),
}

#[test]
fn a_sum_is_its_name_or_one_field() {
    assert_eq!(
        serde_json::to_value(State::Running).expect("encodes"),
        json!("Running")
    );
    let exited = State::Exited(Code::Exit(0));
    assert_eq!(
        serde_json::to_value(&exited).expect("encodes"),
        json!({"Exited": {"Exit": 0}})
    );
    assert_eq!(
        serde_json::from_value::<State>(json!({"Exited": {"Exit": 0}})).ok(),
        Some(exited)
    );
}

#[test]
fn bytes_are_base64_chunks_of_64_kib() {
    let bytes = Bytes(vec![7; 64 * 1024 * 2 + 1]);
    let json = serde_json::to_value(&bytes).expect("encodes");
    let chunks = json.as_array().expect("an array");
    assert_eq!(chunks.len(), 3);
    assert_eq!(
        serde_json::to_value(Bytes(b"hi".to_vec())).expect("encodes"),
        json!(["aGk="])
    );
    assert_eq!(
        serde_json::to_value(Bytes(Vec::new())).expect("encodes"),
        json!([])
    );
    let big = base64_of(&vec![0; 64 * 1024 + 1]);
    assert!(
        serde_json::from_value::<Bytes>(json!([big])).is_err(),
        "an oversize chunk"
    );
    assert!(
        serde_json::from_value::<Bytes>(json!(["!!"])).is_err(),
        "not base64"
    );
}

fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        ".{0,6}".prop_map(Value::from),
    ]
    .prop_recursive(2, 8, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Value::from),
            prop::collection::btree_map("[a-z]{1,3}", inner, 0..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn id() -> impl Strategy<Value = Id> {
    prop_oneof![
        any::<i64>().prop_map(Id::Number),
        "[a-z0-9]{0,6}".prop_map(Id::Text)
    ]
}

fn fault() -> impl Strategy<Value = Fault> {
    prop_oneof![
        "[A-Za-z]{1,6}".prop_map(|name| Fault::Refused {
            name,
            text: "no".into()
        }),
        ".{0,6}".prop_map(Fault::Failed),
        Just(Fault::Malformed(Kind::BadParams, "bad".into())),
    ]
}

fn message() -> impl Strategy<Value = Message> {
    prop_oneof![
        (id(), value()).prop_map(|(id, v)| Message::Reply(Reply::Result(id, v))),
        (prop::option::of(id()), fault()).prop_map(|(id, f)| Message::Reply(Reply::Error(id, f))),
        value().prop_map(|v| Message::Note(Note::Item(v))),
        prop::option::of(fault()).prop_map(|f| Message::Note(Note::End(f))),
    ]
}

proptest! {
    // Bytes up to three chunks long; a few cases cover every chunk boundary.
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn values_round_trip(bytes in prop::collection::vec(any::<u8>(), 0..200_000)) {
        let bytes = Bytes(bytes);
        let json = serde_json::to_string(&bytes).expect("encodes");
        prop_assert_eq!(serde_json::from_str::<Bytes>(&json).expect("decodes"), bytes);
    }

    #[test]
    fn messages_round_trip(message in message()) {
        let line = message.to_line();
        prop_assert!(!line.contains('\n'));
        prop_assert_eq!(Message::read(&line).expect("reads"), message);
    }

    #[test]
    fn requests_round_trip(id in id(), method in "[a-z_]{1,8}", v in value()) {
        let mut params = serde_json::Map::new();
        params.insert("caller".into(), json!("/a"));
        params.insert("x".into(), v);
        let request = Request { id, method, params };
        prop_assert_eq!(Request::read(&request.to_line()), Ok(Some(request)));
    }
}

#[test]
fn messages_are_the_lines_the_design_shows() {
    let lines = [
        (
            Message::Note(Note::Item(json!(1))),
            json!({"jsonrpc":"2.0","method":"item","params":{"value":1}}),
        ),
        (
            Message::Note(Note::End(None)),
            json!({"jsonrpc":"2.0","method":"end"}),
        ),
        (
            Message::Note(Note::End(Some(Fault::Failed("x".into())))),
            json!({"jsonrpc":"2.0","method":"end","params":{"fault":{"code":2,"message":"x"}}}),
        ),
        (
            Message::Reply(Reply::Result(Id::Number(7), json!({}))),
            json!({"jsonrpc":"2.0","id":7,"result":{}}),
        ),
        (
            Message::Reply(Reply::Error(
                None,
                Fault::Malformed(Kind::Parse, "p".into()),
            )),
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"p"}}),
        ),
    ];
    for (message, want) in lines {
        let got: Value = serde_json::from_str(&message.to_line()).expect("json");
        assert_eq!(got, want);
    }
}

#[test]
fn a_bad_request_is_answered_as_the_design_says() {
    let malformed = |line: &str| match Request::read(line) {
        Err(Reply::Error(id, Fault::Malformed(kind, _))) => (id, kind),
        other => panic!("{line}: {other:?}"),
    };
    assert_eq!(malformed("{"), (None, Kind::Parse));
    assert_eq!(malformed("[]"), (None, Kind::Invalid));
    assert_eq!(
        malformed(r#"{"id":1,"method":"m","params":{}}"#),
        (Some(Id::Number(1)), Kind::Invalid)
    );
    assert_eq!(
        malformed(r#"{"jsonrpc":"2.0","id":1,"method":7}"#),
        (Some(Id::Number(1)), Kind::Invalid)
    );
    assert_eq!(
        malformed(r#"{"jsonrpc":"2.0","id":1.5,"method":"m"}"#),
        (None, Kind::Invalid)
    );
    assert_eq!(
        malformed(r#"{"jsonrpc":"2.0","id":null,"method":"m"}"#),
        (None, Kind::Invalid)
    );
    assert_eq!(
        malformed(r#"[{"jsonrpc":"2.0","id":1,"method":"m"}]"#),
        (None, Kind::Invalid)
    );
    assert_eq!(
        malformed(r#"{"jsonrpc":"2.0","id":1,"method":"m","params":[1]}"#),
        (Some(Id::Number(1)), Kind::BadParams)
    );
    // A notification is answered by nothing (JSON-RPC 2.0 §4.1).
    assert_eq!(Request::read(r#"{"jsonrpc":"2.0","method":"m"}"#), Ok(None));
    let ok = Request::read(r#"{"jsonrpc":"2.0","id":"a","method":"m"}"#);
    assert_eq!(
        ok,
        Ok(Some(Request {
            id: Id::Text("a".into()),
            method: "m".into(),
            params: Default::default()
        }))
    );
}
