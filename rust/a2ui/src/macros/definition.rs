//! Declaring a macro (packages/a2ui/src/macros/macro.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! transformers/macros/macro.py, `@macro`, `_MacroMetadata`, the protocol version and name rules). Every macro here
//! targets A2UI v1.0, as the only builder ported is v1.0's. Apache-2.0, as the code it ports.

use std::cell::Cell;
use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Map, Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use super::params::{Param, ParamType, Presence};
use super::schema::{DEFAULT_COMMON_REF_PREFIX, type_schema};
use crate::builder::models::{Record, Value};
use crate::error::{A2uiError, type_error};

/// The protocol families a macro or an expander targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroVersionFamily {
    V0_9,
    V1_0,
}

impl MacroVersionFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            MacroVersionFamily::V0_9 => "0.9",
            MacroVersionFamily::V1_0 => "1.0",
        }
    }
}

/// A protocol version without its leading `v`, as catalog documents write it (`v1.0` → `1.0`).
pub fn to_version_number(version: &str) -> &str {
    version
        .strip_prefix('v')
        .or_else(|| version.strip_prefix('V'))
        .unwrap_or(version)
}

/// The macro family of a protocol version; v0.8 and unknown versions are refused.
pub fn normalize_version_family(version: &str) -> Result<MacroVersionFamily, A2uiError> {
    match to_version_number(version) {
        "0.9" | "0.9.1" => Ok(MacroVersionFamily::V0_9),
        "1.0" => Ok(MacroVersionFamily::V1_0),
        _ => Err(A2uiError::Protocol(format!(
            "Unsupported macro protocol version: '{version}'."
        ))),
    }
}

/// Whether `name` is `Surface` once NFKC-normalized: v1.0 reserves it.
pub fn is_reserved_surface_name(name: &str) -> bool {
    name.nfkc().eq("Surface".chars())
}

/// A UAX #31 identifier: `^[\p{XID_Start}_][\p{XID_Continue}]*$` (`@a2ui/web_core`'s `isValidUax31Identifier`).
pub fn is_valid_uax31_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c == '_' || unicode_ident::is_xid_start(c) => {
            chars.all(unicode_ident::is_xid_continue)
        }
        _ => false,
    }
}

/// Checks a macro's component name against the v1.0 identifier and reservation rules.
pub fn validate_v1_macro_name(name: &str) -> Result<(), A2uiError> {
    if is_reserved_surface_name(name) {
        return Err(A2uiError::Protocol(
            "Macro name 'Surface' is reserved and cannot be used as a component name.".into(),
        ));
    }
    if !is_valid_uax31_identifier(name) {
        return Err(A2uiError::Protocol(format!(
            "Macro name '{name}' must be a valid Unicode identifier."
        )));
    }
    Ok(())
}

/// A parameter of a macro, as the expander reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct MacroParameter {
    pub name: String,
    pub ty: ParamType,
    pub description: Option<String>,
    pub presence: Presence,
    pub default: Value,
}

/// The instance of a macro being expanded: its component id on the surface, when it has one. A macro can make its
/// data paths from it so that two instances on a surface keep their data apart. It has none when the macro is called
/// from another's `render`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MacroInstance {
    pub id: Option<String>,
}

/// What a macro's `render` gets: every parameter given or defaulted, by name (an optional one left out is absent).
pub type RenderArgs = Record;

/// Builds a macro's tree from its coerced arguments: one root node (a [`Value::Node`] or [`Value::Ref`]).
pub type Render =
    Arc<dyn Fn(&RenderArgs, &MacroInstance) -> Result<Value, A2uiError> + Send + Sync>;

/// A registered macro: its name, description and parameters, and the function that builds its tree.
#[derive(Clone)]
pub struct MacroDefinition {
    pub name: String,
    pub description: Option<String>,
    pub parameters: IndexMap<String, MacroParameter>,
    /// The protocol family it targets: always v1.0 here.
    pub target_version: MacroVersionFamily,
    pub render: Render,
}

impl fmt::Debug for MacroDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MacroDefinition")
            .field("name", &self.name)
            .field("parameters", &self.parameters.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Options of a macro's component schema.
#[derive(Debug, Clone, Default)]
pub struct MacroSchemaOptions {
    pub ref_prefix: Option<String>,
    /// Adds `component: {const: name}` (required), as v1.0 catalogs write components.
    pub include_component_const: bool,
}

thread_local! {
    static CALL_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// How deep macros may call each other directly from `render` before it's taken as endless recursion (where the
/// TypeScript overflows its stack, which the expander reports as an `A2uiRecursionError`).
const MAX_CALL_DEPTH: usize = 128;

impl MacroDefinition {
    /// The JSON Schema of the macro as a catalog component.
    pub fn to_json_schema(&self, options: &MacroSchemaOptions) -> Map<String, Json> {
        let prefix = options
            .ref_prefix
            .as_deref()
            .unwrap_or(DEFAULT_COMMON_REF_PREFIX);
        let mut properties = Map::new();
        let mut required = Vec::new();
        if options.include_component_const {
            properties.insert("component".into(), json!({ "const": self.name }));
            required.push(Json::String("component".into()));
        }
        for p in self.parameters.values() {
            properties.insert(
                p.name.clone(),
                Json::Object(type_schema(&p.ty, p.description.as_deref(), prefix)),
            );
            if p.presence == Presence::Required {
                required.push(Json::String(p.name.clone()));
            }
        }
        let mut schema = Map::new();
        schema.insert("type".into(), Json::String("object".into()));
        schema.insert("properties".into(), Json::Object(properties));
        if !required.is_empty() {
            schema.insert("required".into(), Json::Array(required));
        }
        if let Some(d) = self.description.as_deref().filter(|d| !d.is_empty()) {
            schema.insert("description".into(), Json::String(d.to_string()));
        }
        schema
    }

    /// Calls the macro from another macro's `render`, which inlines its tree: `args` with the defaults filled in.
    pub fn call(&self, args: Record) -> Result<Value, A2uiError> {
        let depth = CALL_DEPTH.with(|d| d.get());
        if depth >= MAX_CALL_DEPTH {
            return Err(A2uiError::Recursion(format!(
                "Macro '{}' called itself too deeply.",
                self.name
            )));
        }
        CALL_DEPTH.with(|d| d.set(depth + 1));
        let out = (self.render)(
            &with_defaults(&self.parameters, args),
            &MacroInstance::default(),
        );
        CALL_DEPTH.with(|d| d.set(depth));
        out
    }
}

/// Fills in the defaults of the parameters `args` leaves out.
pub fn with_defaults(parameters: &IndexMap<String, MacroParameter>, args: Record) -> Record {
    let mut out = args;
    for p in parameters.values() {
        if p.presence == Presence::Default && !out.contains_key(&p.name) {
            out.insert(p.name.clone(), p.default.clone());
        }
    }
    out
}

/// A macro, shared: callable from another macro's `render` ([`MacroDefinition::call`]) and registered with a
/// `MacroExpander`.
pub type Macro = Arc<MacroDefinition>;

/// Declares a macro: a high-level component a model can use, which `MacroExpander` lowers to the components `render`
/// builds. Its parameters' types give the component's JSON Schema and how its wire arguments are coerced.
///
/// Fails with a `Protocol` error if `name` is not a valid v1.0 component name.
pub fn define_macro(
    name: &str,
    description: Option<&str>,
    params: Vec<(&str, Param)>,
    render: impl Fn(&RenderArgs, &MacroInstance) -> Result<Value, A2uiError> + Send + Sync + 'static,
) -> Result<Macro, A2uiError> {
    validate_v1_macro_name(name)?;
    let parameters = params
        .into_iter()
        .map(|(n, p)| {
            (
                n.to_string(),
                MacroParameter {
                    name: n.to_string(),
                    ty: p.ty,
                    description: p.description,
                    presence: p.presence,
                    default: p.default,
                },
            )
        })
        .collect();
    Ok(Arc::new(MacroDefinition {
        name: name.to_string(),
        description: description.map(str::to_string),
        parameters,
        target_version: MacroVersionFamily::V1_0,
        render: Arc::new(render),
    }))
}

/// A string argument of `render` (one the parameter's type makes a string).
pub fn arg_str<'a>(args: &'a RenderArgs, name: &str) -> Result<&'a str, A2uiError> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| type_error(format!("Argument '{name}' must be a string.")))
}
