//! Why a call did not answer a value, and its JSON-RPC error object.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Why a call did not answer a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    /// The part refused the call by its contract; `name` is the refusal as the
    /// contract names it.
    #[error("{text}")]
    Refused {
        /// The refusal's name, as `OutOfReach`.
        name: String,
        /// What the caller is told.
        text: String,
    },
    /// The part could not complete the call.
    #[error("{0}")]
    Failed(String),
    /// The request itself was wrong, by JSON-RPC's own errors.
    #[error("{1}")]
    Malformed(Kind, String),
}

/// How a request was wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not JSON.
    Parse,
    /// JSON, but not a request.
    Invalid,
    /// No call by that name.
    Unknown,
    /// The params are not the call's.
    BadParams,
}

impl Fault {
    /// A refusal named `name`.
    pub fn refused(name: impl Into<String>, text: impl Into<String>) -> Fault {
        Fault::Refused {
            name: name.into(),
            text: text.into(),
        }
    }

    /// The request's params are not the call's.
    pub fn bad_params(text: impl Into<String>) -> Fault {
        Fault::Malformed(Kind::BadParams, text.into())
    }
}

const REFUSED: i64 = 1;
const FAILED: i64 = 2;
const PARSE: i64 = -32700;
const INVALID: i64 = -32600;
const UNKNOWN: i64 = -32601;
const BAD_PARAMS: i64 = -32602;

/// A JSON-RPC 2.0 error object (§5.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorObject {
    /// The error's code.
    pub code: i64,
    /// What went wrong, for a person.
    pub message: String,
    /// For a refusal, `{"refused": name}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl From<&Fault> for ErrorObject {
    fn from(fault: &Fault) -> ErrorObject {
        let (code, data) = match fault {
            Fault::Refused { name, .. } => (REFUSED, Some(json!({ "refused": name }))),
            Fault::Failed(_) => (FAILED, None),
            Fault::Malformed(kind, _) => {
                let code = match kind {
                    Kind::Parse => PARSE,
                    Kind::Invalid => INVALID,
                    Kind::Unknown => UNKNOWN,
                    Kind::BadParams => BAD_PARAMS,
                };
                (code, None)
            }
        };
        ErrorObject {
            code,
            message: fault.to_string(),
            data,
        }
    }
}

impl From<ErrorObject> for Fault {
    fn from(error: ErrorObject) -> Fault {
        let text = error.message;
        let name = error
            .data
            .as_ref()
            .and_then(|d| d.get("refused"))
            .and_then(Value::as_str);
        match (error.code, name) {
            (REFUSED, Some(name)) => Fault::Refused {
                name: name.to_owned(),
                text,
            },
            (PARSE, _) => Fault::Malformed(Kind::Parse, text),
            (INVALID, _) => Fault::Malformed(Kind::Invalid, text),
            (UNKNOWN, _) => Fault::Malformed(Kind::Unknown, text),
            (BAD_PARAMS, _) => Fault::Malformed(Kind::BadParams, text),
            _ => Fault::Failed(text),
        }
    }
}
