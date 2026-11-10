//! The hub's calls as wire describes them, and the one dispatch from a
//! call's name and params to the core.

use serde::{Deserialize, Serialize};
use serde_json::Map;
use wire::{Call, Describe, Fault, Kind, decode};

use crate::{
    Caller, Clock, Datastore, Entry, Event, Hub, Live, Path, Schema, Seq, Span, Subscription,
    Topic, Value, Version,
};

/// What a call answers: a value, or a stream.
#[derive(Debug)]
pub enum Answered<R> {
    /// The call's value.
    Value(Value),
    /// A stream's items, from `R`.
    Stream(R),
}

/// The seven calls, in contract order.
pub fn describe() -> Describe {
    let topic = "the topic";
    let subscribe = Call::new("subscribe", "Events of every topic at or below a path.")
        .param::<Path>("path", "the path")
        .optional::<Seq>("after", "resume after this event number")
        .streams::<Event>();
    let calls = vec![
        Call::new(
            "declare",
            "Declare a topic's schema; a new shape makes a new version.",
        )
        .param::<Topic>("topic", topic)
        .param::<Schema>(
            "schema",
            "its kind and the JSON Schema its values must satisfy",
        )
        .returns::<Version>(),
        Call::new(
            "publish",
            "Publish a value to a topic under its current version.",
        )
        .param::<Topic>("topic", topic)
        .param::<Value>("value", "the value")
        .returns::<Entry>(),
        Call::new("remove", "Remove every topic at or below a path.")
            .param::<Path>("path", "the path")
            .returns::<Vec<Topic>>(),
        Call::new("schema", "The schema of one version of a topic.")
            .param::<Topic>("topic", topic)
            .param::<Version>("version", "the version")
            .returns::<Schema>(),
        Call::new("latest", "A state's entry or a series' last, if any.")
            .param::<Topic>("topic", topic)
            .returns::<Option<Entry>>(),
        Call::new("range", "A series' entries whose time is in the span.")
            .param::<Topic>("topic", topic)
            .param::<Span>("span", "the times from `from`, included, to `to`, excluded")
            .returns::<Vec<Entry>>(),
        subscribe,
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the hub's calls are a description: {e}"),
    }
}

#[derive(Deserialize)]
struct Declare {
    topic: Topic,
    schema: Schema,
}

#[derive(Deserialize)]
struct Publish {
    topic: Topic,
    value: Value,
}

#[derive(Deserialize)]
struct Remove {
    path: Path,
}

#[derive(Deserialize)]
struct SchemaOf {
    topic: Topic,
    version: Version,
}

#[derive(Deserialize)]
struct Latest {
    topic: Topic,
}

#[derive(Deserialize)]
struct Range {
    topic: Topic,
    span: Span,
}

#[derive(Deserialize)]
struct Subscribe {
    path: Path,
    after: Option<Seq>,
}

fn json<R>(value: impl Serialize) -> Result<Answered<R>, Fault> {
    serde_json::to_value(value)
        .map(Answered::Value)
        .map_err(|e| Fault::Failed(e.to_string()))
}

impl<S: Datastore, L: Live, C: Clock> Hub<S, L, C> {
    /// Makes the call `method`, as [`describe`] names it, with its `params`.
    pub fn call(
        &self,
        method: &str,
        caller: &Caller,
        params: Map<String, Value>,
    ) -> Result<Answered<Subscription<L::Listener>>, Fault> {
        match method {
            "declare" => {
                let p: Declare = decode(params)?;
                json(self.declare(caller, &p.topic, p.schema)?)
            }
            "publish" => {
                let p: Publish = decode(params)?;
                json(self.publish(caller, &p.topic, p.value)?)
            }
            "remove" => {
                let p: Remove = decode(params)?;
                json(self.remove(caller, &p.path)?)
            }
            "schema" => {
                let p: SchemaOf = decode(params)?;
                json(self.schema(caller, &p.topic, p.version)?)
            }
            "latest" => {
                let p: Latest = decode(params)?;
                json(self.latest(caller, &p.topic)?)
            }
            "range" => {
                let p: Range = decode(params)?;
                json(self.range(caller, &p.topic, p.span)?)
            }
            "subscribe" => {
                let p: Subscribe = decode(params)?;
                Ok(Answered::Stream(self.subscribe(caller, &p.path, p.after)?))
            }
            other => Err(Fault::Malformed(
                Kind::Unknown,
                format!("no call {other:?}"),
            )),
        }
    }
}
