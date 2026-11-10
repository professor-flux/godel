//! The hub's refusals and stream ends reach the wire as
//! `hub/docs/design.md` §1 maps them, by name and text.

use hub::{End, Error, Refused};
use wire::Fault;

fn refused(name: &str, text: &str) -> Fault {
    Fault::Refused {
        name: name.into(),
        text: text.into(),
    }
}

#[test]
fn faults_map_as_the_contract_says() {
    for (refusal, name, text) in [
        (
            Refused::OutOfReach,
            "OutOfReach",
            "the access rule does not let the caller touch the topic or path",
        ),
        (
            Refused::Undeclared,
            "Undeclared",
            "a call on a topic, or a version of it, never declared, or removed",
        ),
        (
            Refused::KindFixed,
            "KindFixed",
            "a declare that changes the topic's kind",
        ),
        (Refused::WrongKind, "WrongKind", "a range on a state topic"),
        (
            Refused::BadShape,
            "BadShape",
            "a declare whose shape is not a valid JSON Schema",
        ),
        (
            Refused::Mismatch,
            "Mismatch",
            "a value that does not satisfy the current version's shape",
        ),
        (
            Refused::Ahead,
            "Ahead",
            "a subscribe from a `Seq` the hub has not reached",
        ),
    ] {
        assert_eq!(Fault::from(Error::Refused(refusal)), refused(name, text));
    }
    assert_eq!(
        Fault::from(Error::Failed("the disk is full".into())),
        Fault::Failed("the disk is full".into())
    );
    assert_eq!(
        End::Behind.fault(),
        refused(
            "Behind",
            "the subscriber fell behind; it resumes from the last `Seq` it saw"
        )
    );
    assert_eq!(
        End::Closed.fault(),
        Fault::Failed(
            "the hub could not go on sending; the subscriber resumes as for `Behind`".into()
        )
    );
}
