//! Values have wire's JSON shapes (`wire/docs/design.md` "Shapes").

#![allow(clippy::unwrap_used)]

use std::num::NonZeroU64;

use hub::{Entry, Event, Kind, Schema, Seq, Span, Time, Version};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{from_value, json, to_value};

fn round_trips<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) {
    let json = to_value(&value).unwrap();
    assert_eq!(from_value::<T>(json).unwrap(), value);
}

fn entry() -> Entry {
    Entry {
        seq: Seq(7),
        time: Time(-5),
        version: Version(NonZeroU64::new(2).unwrap()),
        value: json!({"n": 1}),
    }
}

#[test]
fn values_have_wire_shapes() {
    assert_eq!(to_value(Event::Live(Seq(3))).unwrap(), json!({"Live": 3}));
    assert_eq!(to_value(Kind::State).unwrap(), json!("State"));
    let published = Event::Published {
        topic: wire::Path::parse("/a/t").unwrap(),
        entry: entry(),
    };
    assert_eq!(
        to_value(&published).unwrap(),
        json!({"Published": {"topic": "/a/t", "entry":
            {"seq": 7, "time": -5, "version": 2, "value": {"n": 1}}}})
    );
    let removed = Event::Removed {
        seq: Seq(4),
        topic: wire::Path::parse("/a/t").unwrap(),
    };
    assert_eq!(
        to_value(&removed).unwrap(),
        json!({"Removed": {"seq": 4, "topic": "/a/t"}})
    );
    assert!(from_value::<Version>(json!(0)).is_err());

    round_trips(Kind::Series);
    round_trips(Version(NonZeroU64::new(9).unwrap()));
    round_trips(Seq(1));
    round_trips(Time(i64::MIN));
    round_trips(Schema {
        kind: Kind::State,
        shape: json!({"type": "integer"}),
    });
    round_trips(entry());
    round_trips(Span {
        from: Time(1),
        to: Time(2),
    });
    round_trips(published);
    round_trips(Event::Live(Seq(0)));
    round_trips(removed);
    round_trips(Event::Declared {
        seq: Seq(4),
        topic: wire::Path::root(),
        version: Version(NonZeroU64::MIN),
        schema: Schema {
            kind: Kind::Series,
            shape: json!(true),
        },
    });
    round_trips(hub::End::Behind);
    round_trips(hub::End::Closed);
}
