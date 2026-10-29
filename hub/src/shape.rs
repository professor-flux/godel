//! Shapes are JSON Schemas, draft 2020-12, resolved only from themselves.

use jsonschema::Validator;

use crate::{Error, Refused, Value, failed};

/// A validator for `shape`, or `BadShape` if it is not a valid JSON Schema.
pub(crate) fn check(shape: &Value) -> Result<Validator, Refused> {
    if !jsonschema::draft202012::meta::is_valid(shape) {
        return Err(Refused::BadShape);
    }
    jsonschema::draft202012::new(shape).map_err(|_| Refused::BadShape)
}

/// Whether `value` satisfies a shape the hub already accepted.
pub(crate) fn fits(shape: &Value, value: &Value) -> Result<bool, Error> {
    let validator = jsonschema::draft202012::new(shape).map_err(failed)?;
    Ok(validator.is_valid(value))
}
