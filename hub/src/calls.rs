//! The hub's calls as wire describes them, and the one dispatch from a
//! call's name and params to the core.

use serde::{Deserialize, Serialize};
use serde_json::Map;
use wire::{Call, Describe, Fault, Kind, decode};

use crate::{
    Caller, Clock, Datastore, Entry, Event, Hub, Live, Name, Path, Schema, Seq, Span, Subscription,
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
    let name = "the topic's name, as `report` or `memory/x`";
    let owner = "the topic's owner; the caller if not given";
    let calls = vec![
        Call::new(
            "declare",
            "Declare a topic's schema; a new shape makes a new version.",
        )
        .param::<Name>("name", name)
        .param::<Schema>(
            "schema",
            "its kind and the JSON Schema its values must satisfy",
        )
        .optional::<Path>("owner", owner)
        .returns::<Version>(),
        Call::new(
            "publish",
            "Publish a value to a topic under its current version.",
        )
        .param::<Name>("name", name)
        .param::<Value>("value", "the value")
        .optional::<Path>("owner", owner)
        .returns::<Entry>(),
        Call::new(
            "remove",
            "Remove an owner's topics whose name is at or below a prefix, or all of them.",
        )
        .param::<Path>("owner", "the owner")
        .optional::<Name>("prefix", "only names at or below this one")
        .returns::<Vec<Topic>>(),
        Call::new("schema", "The schema of one version of a topic.")
            .param::<Name>("name", name)
            .param::<Version>("version", "the version")
            .optional::<Path>("owner", owner)
            .returns::<Schema>(),
        Call::new("latest", "A state's entry or a series' last, if any.")
            .param::<Name>("name", name)
            .optional::<Path>("owner", owner)
            .returns::<Option<Entry>>(),
        Call::new("range", "A series' entries whose time is in the span.")
            .param::<Name>("name", name)
            .param::<Span>("span", "the times from `from`, included, to `to`, excluded")
            .optional::<Path>("owner", owner)
            .returns::<Vec<Entry>>(),
        Call::new(
            "subscribe",
            "Events of every topic whose owner is at or below a path, or only those of one name.",
        )
        .optional::<Path>("owner", "the owner; the caller if not given")
        .optional::<Name>("name", "only topics of exactly this name")
        .optional::<Seq>("after", "resume after this event number")
        .streams::<Event>(),
    ];
    match Describe::new(calls) {
        Ok(describe) => describe,
        Err(e) => unreachable!("the hub's calls are a description: {e}"),
    }
}

#[derive(Deserialize)]
struct Declare {
    name: Name,
    schema: Schema,
    owner: Option<Path>,
}

#[derive(Deserialize)]
struct Publish {
    name: Name,
    value: Value,
    owner: Option<Path>,
}

#[derive(Deserialize)]
struct Remove {
    owner: Path,
    prefix: Option<Name>,
}

#[derive(Deserialize)]
struct SchemaOf {
    name: Name,
    version: Version,
    owner: Option<Path>,
}

#[derive(Deserialize)]
struct Latest {
    name: Name,
    owner: Option<Path>,
}

#[derive(Deserialize)]
struct Range {
    name: Name,
    span: Span,
    owner: Option<Path>,
}

#[derive(Deserialize)]
struct Subscribe {
    owner: Option<Path>,
    name: Option<Name>,
    after: Option<Seq>,
}

/// The owner given, or the caller.
fn owner_or(caller: &Caller, owner: Option<Path>) -> Path {
    owner.unwrap_or_else(|| caller.clone())
}

/// The topic `name` of the owner given, or of the caller.
fn topic(caller: &Caller, owner: Option<Path>, name: Name) -> Topic {
    Topic::new(owner_or(caller, owner), name)
}

fn json<R>(value: impl Serialize) -> Result<Answered<R>, Fault> {
    serde_json::to_value(value)
        .map(Answered::Value)
        .map_err(|e| Fault::Failed(e.to_string()))
}

impl<S: Datastore, L: Live, C: Clock> Hub<S, L, C> {
    /// Makes the call `method`, as [`describe`] names it, with its `params`;
    /// a missing `owner` is the caller.
    pub fn call(
        &self,
        method: &str,
        caller: &Caller,
        params: Map<String, Value>,
    ) -> Result<Answered<Subscription<L::Listener>>, Fault> {
        match method {
            "declare" => {
                let p: Declare = decode(params)?;
                let topic = topic(caller, p.owner, p.name);
                json(self.declare(caller, &topic, p.schema)?)
            }
            "publish" => {
                let p: Publish = decode(params)?;
                let topic = topic(caller, p.owner, p.name);
                json(self.publish(caller, &topic, p.value)?)
            }
            "remove" => {
                let p: Remove = decode(params)?;
                json(self.remove(caller, &p.owner, p.prefix.as_ref())?)
            }
            "schema" => {
                let p: SchemaOf = decode(params)?;
                let topic = topic(caller, p.owner, p.name);
                json(self.schema(caller, &topic, p.version)?)
            }
            "latest" => {
                let p: Latest = decode(params)?;
                let topic = topic(caller, p.owner, p.name);
                json(self.latest(caller, &topic)?)
            }
            "range" => {
                let p: Range = decode(params)?;
                let topic = topic(caller, p.owner, p.name);
                json(self.range(caller, &topic, p.span)?)
            }
            "subscribe" => {
                let p: Subscribe = decode(params)?;
                let owner = owner_or(caller, p.owner);
                Ok(Answered::Stream(self.subscribe(
                    caller,
                    &owner,
                    p.name.as_ref(),
                    p.after,
                )?))
            }
            other => Err(Fault::Malformed(
                Kind::Unknown,
                format!("no call {other:?}"),
            )),
        }
    }
}
