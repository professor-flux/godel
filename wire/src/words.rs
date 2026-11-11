//! The command line and the agent tools, built from the parts' descriptions.
//! Both read words through [`Parts::read`], so a tool builds the call the
//! command line would.

use std::collections::HashSet;
use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::{BadDescribe, Call, Describe, Id, Path, Request, Schema};

/// Every part's description, by the part's name.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts(Vec<(String, Describe)>);

/// What words ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Words {
    /// A call.
    Call(Invocation),
    /// Help text, which needs no daemon.
    Help(String),
}

/// A call read from words; `caller` is filled in when it is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    /// The part it is to.
    pub part: String,
    /// The call's name.
    pub method: String,
    /// Its params, without `caller`.
    pub params: Map<String, Value>,
    /// Whether `--json` asked for machine output.
    pub json: bool,
}

/// Words that are no call and no request for help.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Usage(pub String);

/// An agent tool, as a tool protocol lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// Its name.
    pub name: String,
    /// What it does, with every call it reaches.
    pub description: String,
    /// The JSON Schema of its input.
    pub input_schema: Schema,
}

impl Invocation {
    /// The request a direct call from `caller` would send.
    pub fn request(&self, id: Id, caller: &Path) -> Request {
        let mut params = self.params.clone();
        params.insert("caller".into(), Value::String(caller.to_string()));
        Request {
            id,
            method: self.method.clone(),
            params,
        }
    }
}

fn usage(text: impl Into<String>) -> Usage {
    Usage(text.into())
}

/// A word as the value `schema` takes: text as written, else JSON text.
fn value(schema: &Schema, word: &str) -> Result<Value, Usage> {
    if schema.get("type") == Some(&json!("string")) {
        return Ok(Value::String(word.to_owned()));
    }
    serde_json::from_str(word).map_err(|_| usage(format!("{word:?} is not JSON")))
}

impl Parts {
    /// These parts, or why they are not: no two share a name.
    pub fn new(parts: Vec<(String, Describe)>) -> Result<Parts, BadDescribe> {
        let mut names = HashSet::new();
        if let Some((name, _)) = parts.iter().find(|(name, _)| !names.insert(name.as_str())) {
            return Err(BadDescribe(format!("the part {name:?} is named twice")));
        }
        Ok(Parts(parts))
    }

    fn part(&self, name: &str) -> Result<&Describe, Usage> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d)
            .ok_or_else(|| usage(format!("no part {name:?}; try --help")))
    }

    /// Reads `<part> <call>`, then the required params by position, then
    /// `--name value` for optional ones; `--help` at any level asks for help.
    pub fn read(&self, words: &[String]) -> Result<Words, Usage> {
        let help = |w: &[String]| w.first().is_none_or(|w| w == "--help");
        if help(words) {
            return Ok(Words::Help(self.help_top()));
        }
        let part_name = &words[0];
        let part = self.part(part_name)?;
        let rest = &words[1..];
        if help(rest) {
            return Ok(Words::Help(help_part(part_name, part)));
        }
        let call = part
            .call(&rest[0])
            .ok_or_else(|| usage(format!("{part_name} has no call {:?}; try --help", rest[0])))?;
        let rest = &rest[1..];
        if rest.iter().any(|w| w == "--help") {
            return Ok(Words::Help(help_call(part_name, call)));
        }
        let mut params = Map::new();
        let mut json = false;
        let mut positional = Vec::new();
        let mut words = rest.iter();
        while let Some(word) = words.next() {
            if word == "--json" {
                json = true;
            } else if let Some(name) = word.strip_prefix("--") {
                let param = call
                    .param_named(name)
                    .filter(|p| !p.required)
                    .ok_or_else(|| usage(format!("{} takes no --{name}", call.name)))?;
                let word = words
                    .next()
                    .ok_or_else(|| usage(format!("--{name} needs a value")))?;
                if params
                    .insert(name.to_owned(), value(&param.schema, word)?)
                    .is_some()
                {
                    return Err(usage(format!("--{name} given twice")));
                }
            } else {
                positional.push(word);
            }
        }
        let required: Vec<_> = call.required().collect();
        if positional.len() != required.len() {
            return Err(usage(format!("usage: {}", usage_line(part_name, call))));
        }
        for (param, word) in required.into_iter().zip(positional) {
            params.insert(param.name.clone(), value(&param.schema, word)?);
        }
        Ok(Words::Call(Invocation {
            part: part_name.clone(),
            method: call.name.clone(),
            params,
            json,
        }))
    }

    /// The two agent tools: `godel`, taking the command line's words, and
    /// `godel_help`, taking a path into the calls.
    pub fn tools(&self) -> Vec<Tool> {
        let calls = self.call_list();
        vec![
            Tool {
                name: "godel".into(),
                description: format!(
                    "Calls a part of godel with the words of its command line, as [\"hub\", \"publish\", \"/a/state\", \"1\"].\n\n{calls}"
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {"args": {"type": "array", "items": {"type": "string"}, "description": "the words after `godel`"}},
                    "required": ["args"],
                    "additionalProperties": false,
                }),
            },
            Tool {
                name: "godel_help".into(),
                description: format!(
                    "Describes a part or a call, as \"hub publish\"; \"\" lists the parts.\n\n{calls}"
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {"path": {"type": "string", "description": "a part, or a part and a call"}},
                    "required": ["path"],
                    "additionalProperties": false,
                }),
            },
        ]
    }

    /// Reads a tool's input as the command line would read the same words.
    pub fn read_tool(&self, name: &str, input: &Value) -> Result<Words, Usage> {
        match name {
            "godel" => {
                let args = input
                    .get("args")
                    .and_then(Value::as_array)
                    .ok_or_else(|| usage("args: an array of words"))?;
                let words = args
                    .iter()
                    .map(|w| w.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| usage("args: every word is a string"))?;
                self.read(&words)
            }
            "godel_help" => {
                let path = input
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| usage("path: a string"))?;
                let mut words: Vec<String> = path.split_whitespace().map(str::to_owned).collect();
                words.push("--help".into());
                self.read(&words)
            }
            other => Err(usage(format!("no tool {other:?}"))),
        }
    }

    fn call_list(&self) -> String {
        let mut text = String::from("calls:\n");
        for (part, describe) in &self.0 {
            for call in describe.calls() {
                let _ = writeln!(text, "  {part} {}  {}", call.name, call.help);
            }
        }
        text
    }

    fn help_top(&self) -> String {
        let mut text = format!("usage: godel <part> <call> {SHAPE}\n\n{VALUES}\n\nparts:\n");
        for (part, _) in &self.0 {
            let _ = writeln!(text, "  {part}");
        }
        text
    }
}

/// What follows `<call>` in the usage of the top and part levels.
const SHAPE: &str = "[<value>...] [--<name> <value>...] [--json]";

/// How a call's values are written, said where the usage gives no names.
const VALUES: &str = "Each value is one word: text as written, any other value as JSON.\n\
                      A call's --help names its values: the required ones in order, then\n\
                      --<name> <value> for each one it may take.";

fn usage_line(part: &str, call: &Call) -> String {
    let mut line = format!("godel {part} {}", call.name);
    for param in &call.params {
        if param.required {
            let _ = write!(line, " <{}>", param.name);
        } else {
            let _ = write!(line, " [--{0} <{0}>]", param.name);
        }
    }
    line
}

fn help_part(part: &str, describe: &Describe) -> String {
    let mut text = format!("usage: godel {part} <call> {SHAPE}\n\n{VALUES}\n\ncalls:\n");
    for call in describe.calls() {
        let _ = writeln!(text, "  {}  {}", call.name, call.help);
    }
    text
}

fn help_call(part: &str, call: &Call) -> String {
    let mut text = format!("usage: {}\n\n{}\n\n", usage_line(part, call), call.help);
    for param in &call.params {
        let name = if param.required {
            format!("<{}>", param.name)
        } else {
            format!("--{0} <{0}>", param.name)
        };
        let _ = writeln!(text, "  {name}  {}", param.help);
    }
    let output = if call.is_stream() {
        "one JSON line per item"
    } else {
        "the result as JSON"
    };
    let _ = writeln!(text, "  --json  print {output}");
    text
}
