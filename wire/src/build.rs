//! `build`, the first call on every connection.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Id, Path, Request};

/// The `build` call's name.
pub const BUILD: &str = "build";

/// Which build of godel a side runs; two sides speak only when they match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Build(pub String);

/// A daemon's answer to `build`: its own build, matched or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuildAnswer {
    /// The caller's build is the daemon's.
    Matched(Build),
    /// It is not; the daemon serves the caller nothing.
    Mismatch(Build),
}

impl Build {
    /// The daemon's answer, as this build, to a caller of build `theirs`.
    pub fn answer(&self, theirs: &Build) -> BuildAnswer {
        if self == theirs {
            BuildAnswer::Matched(self.clone())
        } else {
            BuildAnswer::Mismatch(self.clone())
        }
    }

    /// The `build` request a caller at `caller` sends first.
    pub fn request(&self, id: Id, caller: &Path) -> Request {
        let mut params = Map::new();
        params.insert("caller".into(), Value::String(caller.to_string()));
        params.insert("build".into(), Value::String(self.0.clone()));
        Request {
            id,
            method: BUILD.into(),
            params,
        }
    }
}
