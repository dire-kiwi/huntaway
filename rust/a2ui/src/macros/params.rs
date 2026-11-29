//! A macro's parameter types (packages/a2ui/src/macros/params.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! transformers/macros/macro.py, the type annotations `@macro` reads). A macro declares its parameters with these, one
//! for each row of the Python README's type table; `schema.rs` maps them to JSON Schema and `coerce.rs` coerces wire
//! arguments to them, as Python does for the annotations. Apache-2.0, as the code it ports.

use serde_json::Value as Json;

use crate::builder::models::{ActionEvent, Record, Value};
use crate::error::{A2uiError, type_error};

/// A parameter type's kind, named as the TypeScript names it (it is in some error messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    String,
    Integer,
    Number,
    Boolean,
    Any,
    Child,
    DynamicChildList,
    Action,
    DataBinding,
    FunctionCall,
    CheckRule,
    Accessibility,
    Extensions,
    LiteralObject,
    DynamicString,
    DynamicNumber,
    DynamicBoolean,
    DynamicStringList,
    DynamicValue,
    ChildList,
    Literal,
    Array,
    Record,
    Object,
    Union,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::String => "string",
            Kind::Integer => "integer",
            Kind::Number => "number",
            Kind::Boolean => "boolean",
            Kind::Any => "any",
            Kind::Child => "child",
            Kind::DynamicChildList => "dynamicChildList",
            Kind::Action => "action",
            Kind::DataBinding => "dataBinding",
            Kind::FunctionCall => "functionCall",
            Kind::CheckRule => "checkRule",
            Kind::Accessibility => "accessibility",
            Kind::Extensions => "extensions",
            Kind::LiteralObject => "literalObject",
            Kind::DynamicString => "dynamicString",
            Kind::DynamicNumber => "dynamicNumber",
            Kind::DynamicBoolean => "dynamicBoolean",
            Kind::DynamicStringList => "dynamicStringList",
            Kind::DynamicValue => "dynamicValue",
            Kind::ChildList => "childList",
            Kind::Literal => "literal",
            Kind::Array => "array",
            Kind::Record => "record",
            Kind::Object => "object",
            Kind::Union => "union",
        }
    }
}

/// Makes a sub-model's value from its coerced fields (a sub-model's class).
pub type Build = fn(&Record) -> Result<Value, A2uiError>;

/// A field of a sub-model (`object`) type.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectField {
    pub name: String,
    pub ty: ParamType,
    pub description: Option<String>,
    pub required: bool,
    pub has_default: bool,
    pub default: Value,
}

/// A sub-model type: its fields, whether it refuses other keys, and what makes its value.
#[derive(Debug, Clone)]
pub struct ObjectType {
    pub fields: Vec<ObjectField>,
    /// Whether keys other than the fields are refused (Pydantic's `extra="forbid"`): `additionalProperties: false`.
    pub closed: bool,
    /// Makes the value from its coerced fields; a plain object when absent.
    pub build: Option<Build>,
}

impl PartialEq for ObjectType {
    /// Equal fields and closedness, and both or neither with a `build` (functions don't compare).
    fn eq(&self, other: &ObjectType) -> bool {
        self.fields == other.fields
            && self.closed == other.closed
            && self.build.is_some() == other.build.is_some()
    }
}

/// A parameter's type: what Python reads from an annotation.
#[derive(Debug, Clone, PartialEq)]
pub enum ParamType {
    /// One of the kinds that take no arguments (not `Literal`, `Array`, `Record`, `Object` or `Union`).
    Simple(Kind),
    Literal(Vec<Json>),
    Array(Box<ParamType>),
    Record(Option<Box<ParamType>>),
    Object(ObjectType),
    Union(Vec<ParamType>),
}

impl ParamType {
    pub fn kind(&self) -> Kind {
        match self {
            ParamType::Simple(k) => *k,
            ParamType::Literal(_) => Kind::Literal,
            ParamType::Array(_) => Kind::Array,
            ParamType::Record(_) => Kind::Record,
            ParamType::Object(_) => Kind::Object,
            ParamType::Union(_) => Kind::Union,
        }
    }
}

/// Whether a parameter must be given, has a default, or may be left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Required,
    Default,
    Optional,
}

/// A macro parameter: its type, description and presence.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub ty: ParamType,
    pub description: Option<String>,
    pub presence: Presence,
    pub default: Value,
}

impl Param {
    pub fn new(ty: ParamType) -> Param {
        Param {
            ty,
            description: None,
            presence: Presence::Required,
            default: Value::Null,
        }
    }

    /// With a description (for the prompt).
    pub fn describe(mut self, description: &str) -> Param {
        self.description = (!description.is_empty()).then(|| description.to_string());
        self
    }

    /// With a default value.
    pub fn with_default(mut self, default: impl Into<Value>) -> Param {
        self.presence = Presence::Default;
        self.default = default.into();
        self
    }

    /// Optional: left out as undefined.
    pub fn optional(mut self) -> Param {
        self.presence = Presence::Optional;
        self
    }
}

const fn simple(kind: Kind) -> ParamType {
    ParamType::Simple(kind)
}

fn aliases(kind: Kind) -> Option<Vec<ParamType>> {
    let binding = simple(Kind::DataBinding);
    let call = simple(Kind::FunctionCall);
    Some(match kind {
        Kind::DynamicString => vec![simple(Kind::String), binding, call],
        Kind::DynamicNumber => vec![simple(Kind::Integer), simple(Kind::Number), binding, call],
        Kind::DynamicBoolean => vec![simple(Kind::Boolean), binding, call],
        Kind::DynamicStringList => vec![
            ParamType::Array(Box::new(simple(Kind::String))),
            binding,
            call,
        ],
        Kind::DynamicValue => vec![
            simple(Kind::String),
            simple(Kind::Number),
            simple(Kind::Integer),
            simple(Kind::Boolean),
            ParamType::Array(Box::new(simple(Kind::Any))),
            simple(Kind::LiteralObject),
            binding,
            call,
        ],
        Kind::ChildList => vec![
            ParamType::Array(Box::new(simple(Kind::Child))),
            simple(Kind::DynamicChildList),
        ],
        _ => return None,
    })
}

/// The members of a union, flattened: nested unions and the aliases that are unions (`DynamicString`…) open up.
pub fn union_members(ty: &ParamType) -> Vec<ParamType> {
    match ty {
        ParamType::Union(members) => members.iter().flat_map(union_members).collect(),
        ParamType::Simple(kind) => aliases(*kind).unwrap_or_else(|| vec![ty.clone()]),
        _ => vec![ty.clone()],
    }
}

fn field(
    name: &str,
    ty: ParamType,
    description: Option<&str>,
    presence: Presence,
    default: Value,
) -> ObjectField {
    ObjectField {
        name: name.to_string(),
        ty,
        description: description.map(str::to_string),
        required: presence == Presence::Required,
        has_default: presence == Presence::Default,
        default,
    }
}

fn required_field(name: &str, ty: ParamType) -> ObjectField {
    field(name, ty, None, Presence::Required, Value::Null)
}

/// A sub-model type of `(name, param)` fields.
pub fn object_type(fields: Vec<(&str, Param)>, closed: bool, build: Option<Build>) -> ParamType {
    ParamType::Object(ObjectType {
        fields: fields
            .into_iter()
            .map(|(name, p)| field(name, p.ty, p.description.as_deref(), p.presence, p.default))
            .collect(),
        closed,
        build,
    })
}

// The fields come coerced (coerce.rs): `userMessage` a string, binding or call, `context` a map of dynamic values.
fn build_action_event(f: &Record) -> Result<Value, A2uiError> {
    let Some(Value::String(name)) = f.get("name") else {
        return Err(type_error("ActionEvent requires a string 'name'."));
    };
    let user_message = match f.get("userMessage") {
        Some(v @ (Value::String(_) | Value::Binding(_) | Value::Call(_))) => {
            Some(Box::new(v.clone()))
        }
        _ => None,
    };
    let context = match f.get("context") {
        Some(Value::Object(o)) if o.values().all(|v| *v != Value::Null) => Some(o.clone()),
        _ => None,
    };
    Ok(Value::ActionEvent(ActionEvent {
        name: name.clone(),
        user_message,
        context,
    }))
}

fn action_event_type() -> ParamType {
    ParamType::Object(ObjectType {
        fields: vec![
            field(
                "name",
                simple(Kind::String),
                Some("The name of the action to be dispatched to the agent."),
                Presence::Required,
                Value::Null,
            ),
            field(
                "userMessage",
                simple(Kind::DynamicString),
                Some(
                    "An optional human-readable message describing the action performed by the user, resolved by the renderer and included in the outbound action message.",
                ),
                Presence::Optional,
                Value::Null,
            ),
            field(
                "context",
                ParamType::Record(Some(Box::new(simple(Kind::DynamicValue)))),
                Some(
                    "A JSON object containing the key-value pairs for the action context. Values can be literals or paths. Use literal values unless the value must be dynamically bound to the data model. Do NOT use paths for static IDs.",
                ),
                Presence::Optional,
                Value::Null,
            ),
        ],
        closed: true,
        build: Some(build_action_event),
    })
}

/// The parameter types, one for each row of the Python README's table (v1.0). Each is required until given
/// [`Param::with_default`] or [`Param::optional`].
pub mod param {
    use super::*;

    /// `str`: a literal string.
    pub fn string() -> Param {
        Param::new(simple(Kind::String))
    }
    /// `int`: a literal integer.
    pub fn integer() -> Param {
        Param::new(simple(Kind::Integer))
    }
    /// `float`: a literal number.
    pub fn number() -> Param {
        Param::new(simple(Kind::Number))
    }
    /// `bool`: a literal boolean.
    pub fn boolean() -> Param {
        Param::new(simple(Kind::Boolean))
    }
    /// `Literal[...]` or an `Enum`: one of `values`.
    pub fn literal<V: Into<Json>>(values: impl IntoIterator<Item = V>) -> Param {
        Param::new(ParamType::Literal(
            values.into_iter().map(Into::into).collect(),
        ))
    }
    /// `Child`: a component, given on the wire as its id.
    pub fn child() -> Param {
        Param::new(simple(Kind::Child))
    }
    /// `ChildList`: a static list of children (ids) or a `{path, componentId}` template.
    pub fn child_list() -> Param {
        Param::new(simple(Kind::ChildList))
    }
    /// `Sequence[Child]`: a static list of children (ids).
    pub fn component_list() -> Param {
        Param::new(ParamType::Array(Box::new(simple(Kind::Child))))
    }
    /// `DynamicChildList`: a `{path, componentId}` template.
    pub fn dynamic_child_list() -> Param {
        Param::new(simple(Kind::DynamicChildList))
    }
    /// `Action`: an event name, an event or call shorthand, or a full action.
    pub fn action() -> Param {
        Param::new(simple(Kind::Action))
    }
    /// `DynamicString`: a string, `{"@path"}` or `{"@call"}`.
    pub fn dynamic_string() -> Param {
        Param::new(simple(Kind::DynamicString))
    }
    pub fn dynamic_number() -> Param {
        Param::new(simple(Kind::DynamicNumber))
    }
    pub fn dynamic_boolean() -> Param {
        Param::new(simple(Kind::DynamicBoolean))
    }
    pub fn dynamic_string_list() -> Param {
        Param::new(simple(Kind::DynamicStringList))
    }
    /// `DynamicValue`: any literal (plain `path`/`call` maps stay literal objects), `{"@path"}` or `{"@call"}`.
    pub fn dynamic_value() -> Param {
        Param::new(simple(Kind::DynamicValue))
    }
    pub fn data_binding() -> Param {
        Param::new(simple(Kind::DataBinding))
    }
    pub fn function_call() -> Param {
        Param::new(simple(Kind::FunctionCall))
    }
    pub fn check_rule() -> Param {
        Param::new(simple(Kind::CheckRule))
    }
    /// `Sequence[CheckRule]`.
    pub fn check_rules() -> Param {
        Param::new(ParamType::Array(Box::new(simple(Kind::CheckRule))))
    }
    /// `AccessibilityAttributes`: a declared one is an argument, not the envelope field.
    pub fn accessibility() -> Param {
        Param::new(simple(Kind::Accessibility))
    }
    /// `Extensions`: an extension map, passed as it is.
    pub fn extensions() -> Param {
        Param::new(simple(Kind::Extensions))
    }
    /// `Any`: passed as it is, except bare `@path`/`@call`/template maps.
    pub fn any() -> Param {
        Param::new(simple(Kind::Any))
    }
    /// `Sequence[T]`.
    pub fn array(items: Param) -> Param {
        Param::new(ParamType::Array(Box::new(items.ty)))
    }
    /// `dict[str, V]`, each value coerced as `V`; with `None`, `dict` (passed as it is).
    pub fn record(values: Option<Param>) -> Param {
        Param::new(ParamType::Record(values.map(|v| Box::new(v.ty))))
    }
    /// A sub-model: an object of `fields`, each coerced by its type. Closed (as the builder's models are) it refuses
    /// other keys and has `additionalProperties: false`; open, it drops them.
    pub fn object(fields: Vec<(&str, Param)>, closed: bool) -> Param {
        Param::new(object_type(fields, closed, None))
    }
    /// A union (`Literal[...] | DataBinding`, `IconName | IconNameSvgPath`…), coerced against its matching branches.
    pub fn union(members: Vec<Param>) -> Param {
        Param::new(ParamType::Union(
            members.into_iter().map(|m| m.ty).collect(),
        ))
    }
    /// The basic catalog's `TabItem`.
    pub fn tab_item() -> Param {
        Param::new(ParamType::Object(ObjectType {
            fields: vec![
                required_field("title", simple(Kind::DynamicString)),
                required_field("child", simple(Kind::Child)),
            ],
            closed: true,
            build: None,
        }))
    }
    /// The basic catalog's `ChoicePickerOption`.
    pub fn choice_picker_option() -> Param {
        Param::new(ParamType::Object(ObjectType {
            fields: vec![
                required_field("label", simple(Kind::DynamicString)),
                required_field("value", simple(Kind::String)),
            ],
            closed: true,
            build: None,
        }))
    }
    /// The basic catalog's `IconNameSvgPath`.
    pub fn icon_name_svg_path() -> Param {
        Param::new(ParamType::Object(ObjectType {
            fields: vec![required_field("svgPath", simple(Kind::DynamicString))],
            closed: true,
            build: None,
        }))
    }
    /// `ActionEvent`: an event's `name`, `userMessage` and `context`.
    pub fn action_event() -> Param {
        Param::new(action_event_type())
    }
}
