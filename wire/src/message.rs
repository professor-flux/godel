//! The JSON-RPC 2.0 objects on a connection, one per line
//! ([JSON-RPC 2.0](https://www.jsonrpc.org/specification)).

use serde_json::{Map, Value, json};

use crate::{ErrorObject, Fault, Kind};

/// A request's id: a number or a string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Id {
    /// A whole number.
    Number(i64),
    /// A string.
    Text(String),
}

impl Id {
    fn to_value(&self) -> Value {
        match self {
            Id::Number(n) => json!(n),
            Id::Text(s) => json!(s),
        }
    }

    fn from_value(value: &Value) -> Option<Id> {
        match value {
            Value::Number(n) => n.as_i64().map(Id::Number),
            Value::String(s) => Some(Id::Text(s.clone())),
            _ => None,
        }
    }
}

/// A call: its id, the call's name, and its named params, `caller` among them.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The id its reply carries.
    pub id: Id,
    /// The call's name.
    pub method: String,
    /// The named params.
    pub params: Map<String, Value>,
}

/// The answer to a request: its value, or a fault; a fault to a request whose
/// id could not be read has none.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The call's value.
    Result(Id, Value),
    /// Why it has none.
    Error(Option<Id>, Fault),
}

/// What a stream sends after its `Result`.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// One item.
    Item(Value),
    /// The stream is over, with the fault that ended it if one did.
    End(Option<Fault>),
}

/// What a daemon sends on a connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The answer to a request.
    Reply(Reply),
    /// A stream's item or end.
    Note(Note),
}

fn malformed(id: Option<Id>, kind: Kind, text: &str) -> Reply {
    Reply::Error(id, Fault::Malformed(kind, text.to_owned()))
}

impl Request {
    /// The request as one line, without its newline.
    pub fn to_line(&self) -> String {
        json!({
            "jsonrpc": "2.0",
            "id": self.id.to_value(),
            "method": self.method,
            "params": self.params,
        })
        .to_string()
    }

    /// Reads a line: the request, `None` for a notification, which is answered
    /// by nothing (§4.1), or the reply that says how the line was wrong.
    pub fn read(line: &str) -> Result<Option<Request>, Reply> {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| malformed(None, Kind::Parse, &format!("not JSON: {e}")))?;
        let Value::Object(mut object) = value else {
            return Err(malformed(None, Kind::Invalid, "not a request object"));
        };
        let id = match object.get("id") {
            None => None,
            Some(v) => match Id::from_value(v) {
                Some(id) => Some(id),
                None => {
                    return Err(malformed(
                        None,
                        Kind::Invalid,
                        "an id is a whole number or a string",
                    ));
                }
            },
        };
        if object.get("jsonrpc") != Some(&json!("2.0")) {
            return Err(malformed(id, Kind::Invalid, "jsonrpc must be \"2.0\""));
        }
        let Some(Value::String(method)) = object.remove("method") else {
            return Err(malformed(id, Kind::Invalid, "method must be a string"));
        };
        let params = match object.remove("params") {
            None => Map::new(),
            Some(Value::Object(params)) => params,
            Some(Value::Array(_)) => {
                return Err(malformed(
                    id,
                    Kind::BadParams,
                    "params are named, never by position",
                ));
            }
            Some(_) => return Err(malformed(id, Kind::Invalid, "params must be an object")),
        };
        Ok(id.map(|id| Request { id, method, params }))
    }
}

impl Message {
    /// The message as one line, without its newline.
    pub fn to_line(&self) -> String {
        let value = match self {
            Message::Reply(Reply::Result(id, value)) => {
                json!({"jsonrpc": "2.0", "id": id.to_value(), "result": value})
            }
            Message::Reply(Reply::Error(id, fault)) => json!({
                "jsonrpc": "2.0",
                "id": id.as_ref().map_or(Value::Null, Id::to_value),
                "error": ErrorObject::from(fault),
            }),
            Message::Note(Note::Item(value)) => {
                json!({"jsonrpc": "2.0", "method": "item", "params": {"value": value}})
            }
            Message::Note(Note::End(None)) => json!({"jsonrpc": "2.0", "method": "end"}),
            Message::Note(Note::End(Some(fault))) => json!({
                "jsonrpc": "2.0",
                "method": "end",
                "params": {"fault": ErrorObject::from(fault)},
            }),
        };
        value.to_string()
    }

    /// Reads a line a daemon sent; a line that is no message is a failure.
    pub fn read(line: &str) -> Result<Message, Fault> {
        let bad = |why: &str| Fault::Failed(format!("the daemon sent {why}"));
        let value: Value =
            serde_json::from_str(line).map_err(|_| bad("a line that is not JSON"))?;
        if value.get("jsonrpc") != Some(&json!("2.0")) {
            return Err(bad("an object that is not JSON-RPC 2.0"));
        }
        let error = |v: &Value| {
            serde_json::from_value::<ErrorObject>(v.clone())
                .map(Fault::from)
                .map_err(|_| bad("an error that is not one"))
        };
        match value.get("method").and_then(Value::as_str) {
            Some("item") => {
                let item = value
                    .pointer("/params/value")
                    .ok_or_else(|| bad("an item with no value"))?;
                Ok(Message::Note(Note::Item(item.clone())))
            }
            Some("end") => {
                let fault = value.pointer("/params/fault").map(error).transpose()?;
                Ok(Message::Note(Note::End(fault)))
            }
            Some(_) => Err(bad("an unknown note")),
            None => {
                let id = value.get("id").and_then(Id::from_value);
                match (value.get("result"), value.get("error"), id) {
                    (Some(result), None, Some(id)) => {
                        Ok(Message::Reply(Reply::Result(id, result.clone())))
                    }
                    (None, Some(e), id) => Ok(Message::Reply(Reply::Error(id, error(e)?))),
                    _ => Err(bad("a reply that is not one")),
                }
            }
        }
    }
}
