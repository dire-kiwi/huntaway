//! Coercing a macro's wire arguments (packages/a2ui/src/macros/coerce.ts, ported from A2UI's Python agent SDK at
//! 5ff1b05f: transformers/macros/processor.py, `_coerce_value`, `_coerce_action` and the predicates they use), with
//! the part of Pydantic's validation of the v1.0 models they rely on (unknown keys and explicit nulls refused). v1.0
//! only: bindings are `{"@path"}` and calls `{"@call"}`. Apache-2.0, as the code it ports.
//!
//! As in the TypeScript, a parameter of a primitive type (`string`, `integer`, `number`, `boolean`, a literal) must get
//! a value of that type (Python leaves that check to the builder models).

use serde_json::{Map, Value as Json};

use super::params::{Kind, ObjectType, ParamType, union_members};
use super::schema::{is_single_child_slot, is_type_from};
use crate::builder::models::{
    AccessibilityAttributes, Action, ActionEvent, CheckRule, DataBinding, DynamicChildList,
    FunctionCall, Record, Value,
};
use crate::error::{A2uiError, type_error};

type JsonObject = Map<String, Json>;

/// The keys of `value` other than `allowed`, refused as Pydantic's `extra="forbid"` does.
fn refuse_extra(value: &JsonObject, allowed: &[&str], model: &str) -> Result<(), A2uiError> {
    let extra: Vec<String> = value
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| format!("'{k}'"))
        .collect();
    if extra.is_empty() {
        Ok(())
    } else {
        Err(type_error(format!(
            "{model} does not accept {}.",
            extra.join(", ")
        )))
    }
}

/// The value under the first of `keys` that is present; an explicit null is refused, as the spec models do.
fn pick<'a>(
    value: &'a JsonObject,
    keys: &[&str],
    model: &str,
) -> Result<Option<&'a Json>, A2uiError> {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if v.is_null() {
                return Err(type_error(format!("{model}.{key} must not be null.")));
            }
            return Ok(Some(v));
        }
    }
    Ok(None)
}

fn need_string(v: Option<&Json>, where_: &str) -> Result<String, A2uiError> {
    match v {
        Some(Json::String(s)) => Ok(s.clone()),
        _ => Err(type_error(format!("{where_} must be a string."))),
    }
}

fn optional_string(v: Option<&Json>, where_: &str) -> Result<Option<String>, A2uiError> {
    v.map(|v| need_string(Some(v), where_)).transpose()
}

/// `DataBinding.model_validate`: `{"@path": …}` (or `{"path": …}`).
pub fn data_binding_from_wire(value: &JsonObject) -> Result<DataBinding, A2uiError> {
    refuse_extra(value, &["@path", "path"], "DataBinding")?;
    Ok(DataBinding::new(need_string(
        pick(value, &["@path", "path"], "DataBinding")?,
        "DataBinding.path",
    )?))
}

/// `FunctionCall.model_validate`: `{"@call": …, "args"?: {…}, "catalogId"?: …}`.
pub fn function_call_from_wire(value: &JsonObject) -> Result<FunctionCall, A2uiError> {
    refuse_extra(
        value,
        &["@call", "call", "args", "catalogId", "catalog_id"],
        "FunctionCall",
    )?;
    let call = need_string(
        pick(value, &["@call", "call"], "FunctionCall")?,
        "FunctionCall.call",
    )?;
    let args = match pick(value, &["args"], "FunctionCall")? {
        None => None,
        Some(Json::Object(a)) => Some(
            a.iter()
                .map(|(k, v)| (k.clone(), Value::from_json(v)))
                .collect::<Record>(),
        ),
        Some(_) => return Err(type_error("FunctionCall.args must be an object.")),
    };
    let catalog_id = optional_string(
        pick(value, &["catalogId", "catalog_id"], "FunctionCall")?,
        "FunctionCall.catalogId",
    )?;
    Ok(FunctionCall::new(call, args, catalog_id))
}

fn is_binding_shape(value: &JsonObject) -> bool {
    value.len() == 1 && (value.contains_key("@path") || value.contains_key("path"))
}

/// A binding or a call, as the `DataBinding | FunctionCall` fields validate one.
fn expression_from_wire(value: &Json, where_: &str) -> Result<Value, A2uiError> {
    let Json::Object(o) = value else {
        return Err(type_error(format!(
            "{where_} must be a data binding or a function call."
        )));
    };
    Ok(if is_binding_shape(o) {
        Value::Binding(data_binding_from_wire(o)?)
    } else {
        Value::Call(function_call_from_wire(o)?)
    })
}

fn dynamic_string_from_wire(value: &Json, where_: &str) -> Result<Value, A2uiError> {
    match value {
        Json::String(s) => Ok(Value::String(s.clone())),
        _ => expression_from_wire(value, where_),
    }
}

fn dynamic_boolean_from_wire(value: &Json, where_: &str) -> Result<Value, A2uiError> {
    match value {
        Json::Bool(b) => Ok(Value::Bool(*b)),
        _ => expression_from_wire(value, where_),
    }
}

/// A `DynamicValue`: a binding or a call; any other object is a literal one, which no `@` directive may start a key of.
fn dynamic_value_from_wire(value: &Json, where_: &str) -> Result<Value, A2uiError> {
    match value {
        Json::String(_) | Json::Number(_) | Json::Bool(_) | Json::Array(_) => {
            Ok(Value::from_json(value))
        }
        Json::Object(o) => {
            if o.contains_key("@path") {
                return Ok(Value::Binding(data_binding_from_wire(o)?));
            }
            if o.contains_key("@call") {
                return Ok(Value::Call(function_call_from_wire(o)?));
            }
            if let Some(directive) = o
                .keys()
                .find(|k| k.starts_with('@') && !k.starts_with("@@"))
            {
                return Err(type_error(format!(
                    "{where_} cannot contain the reserved directive '{directive}'."
                )));
            }
            Ok(Value::from_json(value))
        }
        Json::Null => Err(type_error(format!("{where_} must be a dynamic value."))),
    }
}

/// `ActionEvent.model_validate`: `{name, userMessage?, context?}`.
pub fn action_event_from_wire(value: &JsonObject) -> Result<ActionEvent, A2uiError> {
    refuse_extra(
        value,
        &["name", "userMessage", "user_message", "context"],
        "ActionEvent",
    )?;
    let name = need_string(pick(value, &["name"], "ActionEvent")?, "ActionEvent.name")?;
    let user_message = pick(value, &["userMessage", "user_message"], "ActionEvent")?;
    let context = match pick(value, &["context"], "ActionEvent")? {
        None => None,
        Some(Json::Object(c)) => Some(c),
        Some(_) => return Err(type_error("ActionEvent.context must be an object.")),
    };
    Ok(ActionEvent {
        name,
        user_message: user_message
            .map(|m| dynamic_string_from_wire(m, "ActionEvent.userMessage"))
            .transpose()?
            .map(Box::new),
        context: context
            .map(|c| {
                c.iter()
                    .map(|(k, v)| {
                        Ok((
                            k.clone(),
                            dynamic_value_from_wire(v, &format!("ActionEvent.context.{k}"))?,
                        ))
                    })
                    .collect::<Result<Record, A2uiError>>()
            })
            .transpose()?,
    })
}

/// `Action.model_validate`: `{"event": {…}}` or `{"functionCall": {…}}`, exactly one.
fn action_model_from_wire(value: &JsonObject) -> Result<Action, A2uiError> {
    refuse_extra(value, &["event", "functionCall", "function_call"], "Action")?;
    let event = pick(value, &["event"], "Action")?;
    let call = pick(value, &["functionCall", "function_call"], "Action")?;
    if event.is_none() == call.is_none() {
        return Err(type_error(
            "Action requires exactly one of 'event' or 'function_call'.",
        ));
    }
    if let Some(event) = event {
        let Json::Object(e) = event else {
            return Err(type_error("Action.event must be an object."));
        };
        return Ok(Action::Event(action_event_from_wire(e)?));
    }
    let Some(Json::Object(c)) = call else {
        return Err(type_error("Action.functionCall must be an object."));
    };
    Ok(Action::Call(function_call_from_wire(c)?))
}

/// An `Action` from the shapes inference output uses for one, which all mean the same: the wire form
/// `{"event": {"name": …}}`, the abbreviated `{"event": "name", "userMessage"?, "context"?}`, a bare event body
/// `{"name", "context"?, "userMessage"?}`, and a bare call `{"@call": …}`. Anything else (`{"functionCall": …}`) is
/// the wire form, validated as it is.
pub fn action_from_wire(value: &JsonObject) -> Result<Action, A2uiError> {
    let has_call = value.contains_key("functionCall") || value.contains_key("function_call");
    if let Some(Json::String(inner)) = value.get("event")
        && !has_call
    {
        let mut rest: JsonObject = value
            .iter()
            .filter(|(k, _)| *k != "event")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        rest.insert("name".into(), Json::String(inner.clone()));
        return Ok(Action::Event(action_event_from_wire(&rest)?));
    }
    if !value.contains_key("event") && !has_call {
        if value.contains_key("@call") {
            return Ok(Action::Call(function_call_from_wire(value)?));
        }
        return Ok(Action::Event(action_event_from_wire(value)?));
    }
    action_model_from_wire(value)
}

/// `CheckRule.model_validate`: `{condition, message?}`.
pub fn check_rule_from_wire(value: &JsonObject) -> Result<CheckRule, A2uiError> {
    refuse_extra(value, &["condition", "message"], "CheckRule")?;
    let Some(condition) = pick(value, &["condition"], "CheckRule")? else {
        return Err(type_error("CheckRule requires a 'condition'."));
    };
    let condition = expression_from_wire(condition, "CheckRule.condition")?;
    let message = optional_string(pick(value, &["message"], "CheckRule")?, "CheckRule.message")?;
    Ok(CheckRule {
        condition: Box::new(condition),
        message,
    })
}

/// `AccessibilityAttributes.model_validate`: `{label?, description?, live?, hidden?}`.
pub fn accessibility_from_wire(value: &JsonObject) -> Result<AccessibilityAttributes, A2uiError> {
    const MODEL: &str = "AccessibilityAttributes";
    refuse_extra(value, &["label", "description", "live", "hidden"], MODEL)?;
    let label = pick(value, &["label"], MODEL)?;
    let description = pick(value, &["description"], MODEL)?;
    let live = pick(value, &["live"], MODEL)?;
    let hidden = pick(value, &["hidden"], MODEL)?;
    let live = match live {
        None => None,
        Some(Json::String(l)) if ["off", "polite", "assertive"].contains(&l.as_str()) => {
            Some(l.clone())
        }
        Some(_) => {
            return Err(type_error(
                "AccessibilityAttributes.live must be 'off', 'polite' or 'assertive'.",
            ));
        }
    };
    Ok(AccessibilityAttributes {
        label: label
            .map(|l| dynamic_string_from_wire(l, "AccessibilityAttributes.label"))
            .transpose()?
            .map(Box::new),
        description: description
            .map(|d| dynamic_string_from_wire(d, "AccessibilityAttributes.description"))
            .transpose()?
            .map(Box::new),
        live,
        hidden: hidden
            .map(|h| dynamic_boolean_from_wire(h, "AccessibilityAttributes.hidden"))
            .transpose()?
            .map(Box::new),
    })
}

/// `DynamicChildList.model_validate`, its template id a reference.
fn dynamic_child_list_from_wire(value: &JsonObject) -> Result<DynamicChildList, A2uiError> {
    const MODEL: &str = "DynamicChildList";
    refuse_extra(
        value,
        &[
            "path",
            "data_model_path",
            "dataModelPath",
            "template",
            "componentId",
        ],
        MODEL,
    )?;
    let path = need_string(
        pick(value, &["path", "data_model_path", "dataModelPath"], MODEL)?,
        "DynamicChildList.path",
    )?;
    let template = need_string(
        pick(value, &["template", "componentId"], MODEL)?,
        "DynamicChildList.componentId",
    )?;
    Ok(DynamicChildList {
        path,
        template: Box::new(Value::Ref(template)),
    })
}

fn is_sequence_of(ty: &ParamType, test: impl Fn(&ParamType) -> bool) -> bool {
    union_members(ty)
        .iter()
        .any(|m| matches!(m, ParamType::Array(items) if test(items)))
}

/// `Sequence[Child]` (or a union with one).
fn is_component_sequence(ty: &ParamType) -> bool {
    is_sequence_of(ty, is_single_child_slot)
}

/// `Sequence[CheckRule]` (or a union with one).
fn is_check_rule_sequence(ty: &ParamType) -> bool {
    is_sequence_of(ty, |items| is_type_from(items, &[Kind::CheckRule]))
}

fn is_dict_kind(k: Kind) -> bool {
    matches!(k, Kind::Extensions | Kind::Record | Kind::LiteralObject)
}

/// Takes only maps: `Extensions`, `dict`, `dict[str, V]`, or a union of them.
fn is_dict_only(ty: &ParamType) -> bool {
    let members = union_members(ty);
    !members.is_empty() && members.iter().all(|m| is_dict_kind(m.kind()))
}

/// Admits a map of any shape: `Any`, `Extensions`, `dict…`, or a union with one.
fn permits_arbitrary_dict(ty: &ParamType) -> bool {
    union_members(ty)
        .iter()
        .any(|m| m.kind() == Kind::Any || is_dict_kind(m.kind()))
}

/// The element type of `Sequence[E]` (or of a union holding one).
fn sequence_element_type(ty: &ParamType) -> Option<ParamType> {
    union_members(ty).into_iter().find_map(|m| match m {
        ParamType::Array(items) => Some(*items),
        _ => None,
    })
}

const ANY: ParamType = ParamType::Simple(Kind::Any);

/// The value type of `dict[str, V]` (or of a union holding one): `Any` for `dict` and `Extensions`.
fn dict_value_type(ty: &ParamType) -> Option<ParamType> {
    let mut values = Vec::new();
    for m in union_members(ty) {
        match m {
            ParamType::Simple(Kind::Extensions | Kind::LiteralObject) => return Some(ANY),
            ParamType::Record(None) => return Some(ANY),
            ParamType::Record(Some(v)) if v.kind() == Kind::Any => return Some(ANY),
            ParamType::Record(Some(v)) => values.push(*v),
            _ => {}
        }
    }
    match values.len() {
        0 => None,
        1 => values.pop(),
        _ => Some(ParamType::Union(values)),
    }
}

/// Coerces a sub-model: its fields by their types, then its own checks (unknown keys, required fields, defaults).
fn object_from_wire(
    value: &JsonObject,
    ty: &ObjectType,
    where_: &str,
    macro_name: &str,
) -> Result<Value, A2uiError> {
    if ty.closed {
        let known: Vec<&str> = ty.fields.iter().map(|f| f.name.as_str()).collect();
        refuse_extra(value, &known, where_)?;
    }
    let mut out = Record::new();
    for field in &ty.fields {
        if let Some(v) = value.get(&field.name) {
            if v.is_null() {
                return Err(type_error(format!(
                    "{where_}.{} must not be null.",
                    field.name
                )));
            }
            out.insert(
                field.name.clone(),
                coerce_value(
                    v,
                    &field.ty,
                    &format!("{where_}.{}", field.name),
                    macro_name,
                )?,
            );
        } else if field.required {
            return Err(type_error(format!("{where_} requires '{}'.", field.name)));
        } else if field.has_default {
            out.insert(field.name.clone(), field.default.clone());
        }
    }
    match ty.build {
        Some(build) => build(&out),
        None => Ok(Value::Object(out)),
    }
}

/// JavaScript's `typeof`, with `null` and `array` named, as the primitive check's message has it.
fn type_name(value: &Json) -> &'static str {
    match value {
        Json::Null => "null",
        Json::Array(_) => "array",
        Json::Bool(_) => "boolean",
        Json::Number(_) => "number",
        Json::String(_) => "string",
        Json::Object(_) => "object",
    }
}

fn is_integer(n: &serde_json::Number) -> bool {
    n.is_i64()
        || n.is_u64()
        || n.as_f64()
            .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
}

/// A primitive parameter's value must be of its type (see the header).
fn check_primitive(
    value: &Json,
    ty: &ParamType,
    where_: &str,
    macro_name: &str,
) -> Result<(), A2uiError> {
    let fail = |expected: &str| {
        Err(type_error(format!(
            "Parameter '{where_}' of macro '{macro_name}' expects {expected}, got {}.",
            type_name(value)
        )))
    };
    match ty {
        ParamType::Simple(Kind::String) if !value.is_string() => fail("a string"),
        ParamType::Simple(Kind::Integer) if !matches!(value, Json::Number(n) if is_integer(n)) => {
            fail("an integer")
        }
        ParamType::Simple(Kind::Number) if !value.is_number() => fail("a number"),
        ParamType::Simple(Kind::Boolean) if !value.is_boolean() => fail("a boolean"),
        ParamType::Literal(values) if !values.iter().any(|v| literal_eq(v, value)) => {
            fail(&format!(
                "one of {}",
                serde_json::to_string(values).unwrap_or_default()
            ))
        }
        _ => Ok(()),
    }
}

/// `===` of two JSON primitives (numbers by value).
fn literal_eq(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        (Json::Object(_) | Json::Array(_), _) => false,
        _ => a == b,
    }
}

/// Coerces a JSON wire argument to the builder value its parameter type declares (Python's `_coerce_value`).
pub fn coerce_value(
    value: &Json,
    ty: &ParamType,
    where_: &str,
    macro_name: &str,
) -> Result<Value, A2uiError> {
    let is_any = ty.kind() == Kind::Any;

    // 1. A single child slot: a component id becomes a reference.
    if let Json::String(id) = value
        && is_single_child_slot(ty)
    {
        return Ok(Value::Ref(id.clone()));
    }

    // 2. A list of child slots: ids become references.
    if let Json::Array(items) = value
        && is_component_sequence(ty)
    {
        return Ok(Value::Array(
            items
                .iter()
                .map(|x| {
                    if let Json::String(s) = x {
                        Value::Ref(s.clone())
                    } else {
                        Value::from_json(x)
                    }
                })
                .collect(),
        ));
    }

    if let Json::Object(o) = value {
        // 3. A template: {"path": "/…", "componentId": "…"}.
        if !is_dict_only(ty)
            && ((is_type_from(ty, &[Kind::DynamicChildList])
                && (o.contains_key("componentId") || o.contains_key("template")))
                || (is_any
                    && o.len() == 2
                    && o.contains_key("path")
                    && o.contains_key("componentId")
                    && o.values()
                        .all(|v| matches!(v, Json::String(s) if !s.is_empty()))))
        {
            return Ok(Value::DynamicChildList(dynamic_child_list_from_wire(o)?));
        }
        // 4. A data binding: {"@path": "/…"}.
        if o.len() == 1
            && let Some(Json::String(path)) = o.get("@path")
            && (is_type_from(ty, &[Kind::DataBinding]) || is_any)
            && !is_dict_only(ty)
        {
            return Ok(Value::Binding(DataBinding::new(path.clone())));
        }
    }

    // 5. Action shorthands. Action itself has none; the ones a model naturally writes are mapped here.
    if is_type_from(ty, &[Kind::Action]) {
        match value {
            Json::String(name) => return Ok(Value::Action(Action::event(name.clone()))),
            Json::Object(o) => return Ok(Value::Action(action_from_wire(o)?)),
            _ => {}
        }
    }

    if let Json::Object(o) = value {
        // 6. A function call: {"@call": "…", …}.
        if o.contains_key("@call")
            && (is_type_from(ty, &[Kind::FunctionCall]) || is_any)
            && !is_dict_only(ty)
        {
            return Ok(Value::Call(function_call_from_wire(o)?));
        }
        // 7. A check rule.
        if is_type_from(ty, &[Kind::CheckRule]) {
            return Ok(Value::CheckRule(check_rule_from_wire(o)?));
        }
    }
    if let Json::Array(items) = value
        && is_check_rule_sequence(ty)
    {
        return items
            .iter()
            .map(|x| {
                if let Json::Object(o) = x {
                    check_rule_from_wire(o).map(Value::CheckRule)
                } else {
                    Ok(Value::from_json(x))
                }
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }

    if let Json::Object(o) = value {
        // 8. Accessibility attributes.
        if is_type_from(ty, &[Kind::Accessibility]) {
            return Ok(Value::Accessibility(accessibility_from_wire(o)?));
        }
        // 9. Structured sub-models (TabItem, ChoicePickerOption, IconNameSvgPath, ActionEvent…): the first branch that
        // takes it.
        let mut last_error = None;
        for branch in union_members(ty) {
            if let ParamType::Object(b) = branch {
                match object_from_wire(o, &b, where_, macro_name) {
                    Ok(v) => return Ok(v),
                    Err(e) => last_error = Some(e),
                }
            }
        }
        if let Some(e) = last_error
            && !permits_arbitrary_dict(ty)
        {
            return Err(e);
        }
    }

    // 10. Typed sequences (Sequence[TabItem]…), item by item.
    if let Json::Array(items) = value
        && let Some(element) = sequence_element_type(ty)
        && element.kind() != Kind::Any
    {
        return items
            .iter()
            .enumerate()
            .map(|(i, item)| coerce_value(item, &element, &format!("{where_}[{i}]"), macro_name))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }

    if let Json::Object(o) = value {
        // 11. Typed string-keyed maps (dict[str, Child], dict[str, DynamicString]…), value by value.
        if let Some(value_type) = dict_value_type(ty)
            && value_type.kind() != Kind::Any
        {
            return o
                .iter()
                .map(|(k, v)| {
                    Ok((
                        k.clone(),
                        coerce_value(v, &value_type, &format!("{where_}['{k}']"), macro_name)?,
                    ))
                })
                .collect::<Result<Record, _>>()
                .map(Value::Object);
        }
        if !permits_arbitrary_dict(ty) {
            return Err(type_error(format!(
                "Parameter '{where_}' of macro '{macro_name}' expects {}, got dict.",
                ty.kind().name()
            )));
        }
    }

    check_primitive(value, ty, where_, macro_name)?;
    Ok(Value::from_json(value))
}
