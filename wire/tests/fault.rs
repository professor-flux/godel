//! Faults round-trip: every fault encodes to its JSON-RPC error and decodes
//! back to the same fault; no refusal decodes as a failure, and every other
//! error code decodes as a failure.

use proptest::prelude::*;
use serde_json::json;
use wire::{ErrorObject, Fault, Kind};

fn fault() -> impl Strategy<Value = Fault> {
    let kind = prop_oneof![
        Just(Kind::Parse),
        Just(Kind::Invalid),
        Just(Kind::Unknown),
        Just(Kind::BadParams),
    ];
    prop_oneof![
        ("[A-Za-z]{1,8}", ".{0,8}").prop_map(|(name, text)| Fault::Refused { name, text }),
        ".{0,8}".prop_map(Fault::Failed),
        (kind, ".{0,8}").prop_map(|(kind, text)| Fault::Malformed(kind, text)),
    ]
}

proptest! {
    #[test]
    fn faults_round_trip(fault in fault()) {
        let error = ErrorObject::from(&fault);
        let json = serde_json::to_value(&error).expect("encodes");
        let back: ErrorObject = serde_json::from_value(json).expect("decodes");
        prop_assert_eq!(Fault::from(back), fault);
    }

    #[test]
    fn every_other_code_is_a_failure(code in any::<i64>(), text in ".{0,8}") {
        prop_assume!(![1, -32700, -32600, -32601, -32602].contains(&code));
        let error: ErrorObject =
            serde_json::from_value(json!({"code": code, "message": text})).expect("decodes");
        prop_assert_eq!(Fault::from(error), Fault::Failed(text));
    }
}

#[test]
fn faults_are_the_codes_the_design_names() {
    let cases = [
        (
            Fault::Refused {
                name: "OutOfReach".into(),
                text: "far".into(),
            },
            json!({"code": 1, "message": "far", "data": {"refused": "OutOfReach"}}),
        ),
        (
            Fault::Failed("broke".into()),
            json!({"code": 2, "message": "broke"}),
        ),
        (
            Fault::Malformed(Kind::Parse, "p".into()),
            json!({"code": -32700, "message": "p"}),
        ),
        (
            Fault::Malformed(Kind::Invalid, "i".into()),
            json!({"code": -32600, "message": "i"}),
        ),
        (
            Fault::Malformed(Kind::Unknown, "u".into()),
            json!({"code": -32601, "message": "u"}),
        ),
        (
            Fault::Malformed(Kind::BadParams, "b".into()),
            json!({"code": -32602, "message": "b"}),
        ),
    ];
    for (fault, want) in cases {
        assert_eq!(
            serde_json::to_value(ErrorObject::from(&fault)).expect("encodes"),
            want
        );
    }
}

#[test]
fn a_refusal_without_its_name_is_a_failure() {
    let error: ErrorObject =
        serde_json::from_value(json!({"code": 1, "message": "x"})).expect("decodes");
    assert_eq!(Fault::from(error), Fault::Failed("x".into()));
}
