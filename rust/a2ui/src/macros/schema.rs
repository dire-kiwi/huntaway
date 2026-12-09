//! A parameter type's JSON Schema (packages/a2ui/src/macros/schema.ts, ported from A2UI's Python agent SDK at
//! 5ff1b05f: transformers/macros/macro.py, `_map_type_hint_to_schema` and the slot predicates it and processor.py
//! share), v1.0 only: a single child is `Child`. Apache-2.0, as the code it ports.

use serde_json::{Map, Value as Json, json};

use super::params::{Kind, ParamType, union_members};

/// Where the common types are referenced from in a synthesized schema.
pub const DEFAULT_COMMON_REF_PREFIX: &str = "common_types.json#/$defs/";

/// Whether `ty` or one of its union members is of one of `kinds` (Python's `_is_type_from`).
pub fn is_type_from(ty: &ParamType, kinds: &[Kind]) -> bool {
    union_members(ty).iter().any(|m| kinds.contains(&m.kind()))
}

/// A single child slot: `Child`, or a union of them.
pub fn is_single_child_slot(ty: &ParamType) -> bool {
    match ty {
        ParamType::Simple(Kind::Child) => true,
        ParamType::Union(_) => {
            let members = union_members(ty);
            !members.is_empty() && members.iter().all(is_single_child_slot)
        }
        _ => false,
    }
}

/// A child list slot: `Sequence[Child]`, `DynamicChildList` or `ChildList` (or a union with one).
pub fn is_child_list_slot(ty: &ParamType) -> bool {
    match ty {
        ParamType::Simple(Kind::DynamicChildList) => true,
        ParamType::Array(items) => is_single_child_slot(items),
        ParamType::Union(_) | ParamType::Simple(Kind::ChildList) => child_list(&union_members(ty)),
        _ => false,
    }
}

fn child_list(members: &[ParamType]) -> bool {
    !members.is_empty()
        && members
            .iter()
            .all(|m| is_child_list_slot(m) || is_single_child_slot(m))
        && members.iter().any(is_child_list_slot)
}

fn is_expr(ty: &ParamType) -> bool {
    matches!(ty.kind(), Kind::DataBinding | Kind::FunctionCall)
}

fn dynamic_ref(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::DynamicValue => "DynamicValue",
        Kind::DynamicStringList => "DynamicStringList",
        Kind::DynamicString => "DynamicString",
        Kind::DynamicNumber => "DynamicNumber",
        Kind::DynamicBoolean => "DynamicBoolean",
        _ => return None,
    })
}

fn direct_ref(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::DataBinding => "DataBinding",
        Kind::Action => "Action",
        Kind::CheckRule => "CheckRule",
        Kind::Accessibility => "AccessibilityAttributes",
        Kind::FunctionCall => "FunctionCall",
        Kind::Extensions => "Extensions",
        _ => return None,
    })
}

fn primitive_type(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::String => "string",
        Kind::Integer => "integer",
        Kind::Number => "number",
        Kind::Boolean => "boolean",
        _ => return None,
    })
}

const PRIMITIVE: [Kind; 4] = [Kind::String, Kind::Integer, Kind::Number, Kind::Boolean];

fn object(v: Json) -> Map<String, Json> {
    match v {
        Json::Object(m) => m,
        _ => Map::new(),
    }
}

/// The JSON Schema of a parameter of type `ty`, with `description` when there is one (a non-empty one).
pub fn type_schema(
    ty: &ParamType,
    description: Option<&str>,
    ref_prefix: &str,
) -> Map<String, Json> {
    let described = |mut schema: Map<String, Json>| {
        if let Some(d) = description.filter(|d| !d.is_empty()) {
            schema.insert("description".into(), Json::String(d.to_string()));
        }
        schema
    };
    let reference =
        |name: &str| described(object(json!({ "$ref": format!("{ref_prefix}{name}") })));

    if let Some(dynamic) = dynamic_ref(ty.kind()) {
        return reference(dynamic);
    }

    if matches!(ty.kind(), Kind::Union | Kind::ChildList) {
        let members = union_members(ty);
        if members.len() == 1 {
            return type_schema(&members[0], description, ref_prefix);
        }
        let exprs: Vec<&ParamType> = members.iter().filter(|m| is_expr(m)).collect();
        let values: Vec<ParamType> = members.iter().filter(|m| !is_expr(m)).cloned().collect();
        let only = |kinds: &[Kind]| values.iter().all(|m| kinds.contains(&m.kind()));
        if !exprs.is_empty() && !values.is_empty() {
            if only(&[Kind::String]) {
                return reference("DynamicString");
            }
            if only(&[Kind::Integer, Kind::Number]) {
                return reference("DynamicNumber");
            }
            if only(&[Kind::Boolean]) {
                return reference("DynamicBoolean");
            }
            if PRIMITIVE
                .iter()
                .all(|k| values.iter().any(|m| m.kind() == *k))
            {
                return reference("DynamicValue");
            }
            if child_list(&values) {
                return reference("ChildList");
            }
            if let [ParamType::Array(items)] = values.as_slice()
                && items.kind() == Kind::String
            {
                return reference("DynamicStringList");
            }
            if values.iter().all(is_single_child_slot) {
                return reference("Child");
            }
        }
        if child_list(&members) {
            return reference("ChildList");
        }
        if members.iter().all(is_single_child_slot) {
            return reference("Child");
        }
        let one_of: Vec<Json> = members
            .iter()
            .map(|m| Json::Object(type_schema(m, None, ref_prefix)))
            .collect();
        return described(object(json!({ "oneOf": one_of })));
    }

    if let ParamType::Literal(values) = ty {
        if values.iter().all(Json::is_string) {
            return described(object(json!({ "type": "string", "enum": values })));
        }
        if values.iter().all(Json::is_number) {
            return described(object(json!({ "type": "number", "enum": values })));
        }
        return described(object(json!({ "enum": values })));
    }

    if let Some(direct) = direct_ref(ty.kind()) {
        return reference(direct);
    }
    if is_child_list_slot(ty) {
        return reference("ChildList");
    }
    if is_single_child_slot(ty) {
        return reference("Child");
    }

    if let ParamType::Object(o) = ty {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for f in &o.fields {
            properties.insert(
                f.name.clone(),
                Json::Object(type_schema(&f.ty, f.description.as_deref(), ref_prefix)),
            );
            if f.required {
                required.push(Json::String(f.name.clone()));
            }
        }
        let mut schema = object(json!({ "type": "object", "properties": properties }));
        if !required.is_empty() {
            schema.insert("required".into(), Json::Array(required));
        }
        if o.closed {
            schema.insert("additionalProperties".into(), Json::Bool(false));
        }
        return described(schema);
    }

    if let Some(p) = primitive_type(ty.kind()) {
        return described(object(json!({ "type": p })));
    }
    match ty {
        ParamType::Array(items) => described(object(
            json!({ "type": "array", "items": type_schema(items, None, ref_prefix) }),
        )),
        ParamType::Simple(Kind::Any) => described(Map::new()),
        ParamType::Record(values) => match values.as_deref() {
            Some(v) if v.kind() != Kind::Any => described(object(
                json!({ "type": "object", "additionalProperties": type_schema(v, None, ref_prefix) }),
            )),
            _ => described(object(json!({ "type": "object" }))),
        },
        ParamType::Simple(Kind::LiteralObject) => described(object(json!({ "type": "object" }))),
        _ => described(object(json!({ "type": "string" }))),
    }
}
