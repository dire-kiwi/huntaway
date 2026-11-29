//! Running one macro (packages/a2ui/src/macros/processor.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! transformers/macros/processor.py, `_MacroProcessor.expand`): coerces its wire arguments, calls its `render`, and
//! flattens the tree under the instance's id. Apache-2.0, as the code it ports.

use serde_json::{Map, Value as Json};

use super::coerce::coerce_value;
use super::definition::{
    MacroDefinition, MacroInstance, MacroVersionFamily, is_reserved_surface_name,
    normalize_version_family, validate_v1_macro_name, with_defaults,
};
use super::params::Presence;
use crate::builder::flatten::{WireComponent, flatten_component_tree};
use crate::builder::models::{Record, Value};
use crate::error::{A2uiError, type_error};

/// JavaScript's `typeof` of what a macro returned, for the message when it isn't a node.
fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        _ => "object",
    }
}

/// The single root a macro returned, or a `TypeError` (Python's checks of the returned value).
fn root_of(name: &str, result: Value) -> Result<Value, A2uiError> {
    if let Value::Array(items) = result {
        let len = items.len();
        return match <[Value; 1]>::try_from(items) {
            Ok([only]) if only.is_root() => Ok(only),
            _ => Err(type_error(format!(
                "Macro '{name}' must return a single root ComponentBuilderNode, got sequence of length {len}."
            ))),
        };
    }
    if !result.is_root() {
        return Err(type_error(format!(
            "Macro '{name}' must return a ComponentBuilderNode, got {}.",
            type_of(&result)
        )));
    }
    Ok(result)
}

/// Runs the macro `meta` with wire `args` and returns its flat components, the root under `instance_id`.
///
/// Fails with a `Protocol` error if the macro cannot run under `protocol_version` or emits a `Surface` component; a
/// `Type` error if an argument does not coerce, is not declared, or a required one is missing, or `render` returns
/// something other than one root node; or whatever `render` fails with.
pub fn expand_macro(
    meta: &MacroDefinition,
    args: &Map<String, Json>,
    instance_id: Option<&str>,
    protocol_version: Option<&str>,
    default_family: Option<MacroVersionFamily>,
) -> Result<Vec<WireComponent>, A2uiError> {
    let env_family = match protocol_version {
        Some(v) => Some(normalize_version_family(v)?),
        None => default_family,
    };
    if let Some(family) = env_family
        && meta.target_version != family
    {
        return Err(A2uiError::Protocol(format!(
            "Cannot expand v{} macro '{}' under A2UI protocol {}.",
            meta.target_version.as_str(),
            meta.name,
            protocol_version.unwrap_or(family.as_str())
        )));
    }

    // Coerce the wire arguments to builder values. Python then calls the function with them as keyword arguments,
    // which fails on an undeclared one or a missing required one: so does this.
    let mut coerced = Record::new();
    for (name, value) in args {
        let Some(p) = meta.parameters.get(name) else {
            return Err(type_error(format!(
                "Macro '{}' got an unexpected argument '{name}'.",
                meta.name
            )));
        };
        coerced.insert(name.clone(), coerce_value(value, &p.ty, name, &meta.name)?);
    }
    for p in meta.parameters.values() {
        if p.presence == Presence::Required && !coerced.contains_key(&p.name) {
            return Err(type_error(format!(
                "Macro '{}' is missing the required argument '{}'.",
                meta.name, p.name
            )));
        }
    }

    let instance = MacroInstance {
        id: instance_id.map(str::to_string),
    };
    let root = root_of(
        &meta.name,
        (meta.render)(&with_defaults(&meta.parameters, coerced), &instance)?,
    )?;
    let flattened = flatten_component_tree(&root, instance_id);
    validate_v1_macro_name(&meta.name)?;
    for comp in &flattened {
        if let Some(Json::String(name)) = comp.get("component")
            && is_reserved_surface_name(name)
        {
            return Err(A2uiError::Protocol(format!(
                "Macro '{}' emitted reserved component name 'Surface'.",
                meta.name
            )));
        }
    }
    Ok(flattened)
}
