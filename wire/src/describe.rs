//! The one description of a part's calls, from which its server, the command
//! line and agent tools are built.

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{BUILD, Fault, Kind, Path, Request};

/// A JSON Schema (2020-12).
pub type Schema = Value;

/// The schema of `T`, as `schemars` derives it.
pub fn schema_of<T: schemars::JsonSchema>() -> Schema {
    Value::from(schemars::SchemaGenerator::default().into_root_schema_for::<T>())
}

/// Every call a part offers. [`Describe::new`] is its only constructor, so no
/// description takes `caller`, names a call `build`, or names one thing twice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Call>", into = "Vec<Call>")]
pub struct Describe(Vec<Call>);

/// One call: what it takes, what it answers and, for a stream, each item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    /// Its name, as its part's contract names it.
    pub name: String,
    /// What it does, for a person.
    pub help: String,
    /// What it takes, required ones first in contract order.
    pub params: Vec<Param>,
    /// What it answers.
    pub result: Schema,
    /// What each item is; a call with one is a stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Schema>,
}

/// One named param of a call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Param {
    /// Its name.
    pub name: String,
    /// What it is, for a person.
    pub help: String,
    /// The values it takes.
    pub schema: Schema,
    /// Whether every request must carry it.
    pub required: bool,
}

/// Names a param may not take: `caller` is filled in by whoever calls, `help`
/// and `json` are the command line's own flags.
const RESERVED: [&str; 3] = ["caller", "help", "json"];

impl Call {
    /// A call that takes nothing and answers any value.
    pub fn new(name: impl Into<String>, help: impl Into<String>) -> Call {
        Call {
            name: name.into(),
            help: help.into(),
            params: Vec::new(),
            result: Value::Bool(true),
            item: None,
        }
    }

    /// Adds a required param of type `T`.
    pub fn param<T: schemars::JsonSchema>(self, name: &str, help: &str) -> Call {
        self.with(name, help, schema_of::<T>(), true)
    }

    /// Adds an optional param of type `T`.
    pub fn optional<T: schemars::JsonSchema>(self, name: &str, help: &str) -> Call {
        self.with(name, help, schema_of::<T>(), false)
    }

    /// Sets what it answers.
    pub fn returns<T: schemars::JsonSchema>(mut self) -> Call {
        self.result = schema_of::<T>();
        self
    }

    /// Makes it a stream of `T` items; its `Result` is `null`.
    pub fn streams<T: schemars::JsonSchema>(mut self) -> Call {
        self.result = schema_of::<()>();
        self.item = Some(schema_of::<T>());
        self
    }

    fn with(mut self, name: &str, help: &str, schema: Schema, required: bool) -> Call {
        self.params.push(Param {
            name: name.into(),
            help: help.into(),
            schema,
            required,
        });
        self
    }

    /// Whether it is a stream.
    pub fn is_stream(&self) -> bool {
        self.item.is_some()
    }

    /// The required params, in contract order.
    pub fn required(&self) -> impl Iterator<Item = &Param> {
        self.params.iter().filter(|p| p.required)
    }

    /// The param named `name`.
    pub fn param_named(&self, name: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.name == name)
    }
}

/// A description that breaks a rule [`Describe::new`] keeps.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a description: {0}")]
pub struct BadDescribe(pub String);

impl Describe {
    /// The description of these calls, or why it is not one.
    pub fn new(calls: Vec<Call>) -> Result<Describe, BadDescribe> {
        let mut names = HashSet::new();
        for call in &calls {
            if call.name == BUILD || !names.insert(call.name.as_str()) {
                return Err(BadDescribe(format!(
                    "the call {:?} is named twice or is build",
                    call.name
                )));
            }
            let mut params = HashSet::new();
            for param in &call.params {
                if RESERVED.contains(&param.name.as_str()) || !params.insert(param.name.as_str()) {
                    return Err(BadDescribe(format!(
                        "{}: the param {:?} is reserved or named twice",
                        call.name, param.name
                    )));
                }
            }
            if call
                .params
                .iter()
                .skip_while(|p| p.required)
                .any(|p| p.required)
            {
                return Err(BadDescribe(format!(
                    "{}: a required param after an optional one",
                    call.name
                )));
            }
        }
        Ok(Describe(calls))
    }

    /// The calls, in contract order.
    pub fn calls(&self) -> &[Call] {
        &self.0
    }

    /// The call named `name`.
    pub fn call(&self, name: &str) -> Option<&Call> {
        self.0.iter().find(|c| c.name == name)
    }

    /// The request as its call takes it, or the fault that answers it: an
    /// unknown call, or params that are not the call's.
    pub fn check(&self, mut request: Request) -> Result<Checked<'_>, Fault> {
        let call = self.call(&request.method).ok_or_else(|| {
            Fault::Malformed(Kind::Unknown, format!("no call {:?}", request.method))
        })?;
        let caller = match request.params.remove("caller") {
            Some(Value::String(text)) => {
                Path::parse(&text).map_err(|e| Fault::bad_params(format!("caller: {e}")))?
            }
            _ => return Err(Fault::bad_params("caller: a path is required")),
        };
        for (name, value) in &request.params {
            let param = call.param_named(name).ok_or_else(|| {
                Fault::bad_params(format!("{name}: not a param of {}", call.name))
            })?;
            let validator = jsonschema::draft202012::new(&param.schema).map_err(|e| {
                Fault::Failed(format!("{name}: the description's schema is not one: {e}"))
            })?;
            if let Err(e) = validator.validate(value) {
                return Err(Fault::bad_params(format!("{name}: {e}")));
            }
        }
        if let Some(missing) = call
            .required()
            .find(|p| !request.params.contains_key(&p.name))
        {
            return Err(Fault::bad_params(format!("{}: required", missing.name)));
        }
        Ok(Checked {
            call,
            caller,
            params: request.params,
        })
    }
}

impl TryFrom<Vec<Call>> for Describe {
    type Error = BadDescribe;

    fn try_from(calls: Vec<Call>) -> Result<Describe, BadDescribe> {
        Describe::new(calls)
    }
}

impl From<Describe> for Vec<Call> {
    fn from(describe: Describe) -> Vec<Call> {
        describe.0
    }
}

/// A request its description accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked<'a> {
    /// The call it names.
    pub call: &'a Call,
    /// Who called.
    pub caller: Path,
    /// Its params, without `caller`, each as its schema says.
    pub params: Map<String, Value>,
}

/// The params as `T`, or `BadParams` if they are not one.
pub fn decode<T: DeserializeOwned>(params: Map<String, Value>) -> Result<T, Fault> {
    serde_json::from_value(Value::Object(params)).map_err(|e| Fault::bad_params(e.to_string()))
}
