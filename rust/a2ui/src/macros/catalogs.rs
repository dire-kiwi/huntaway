//! Inference catalogs with macros (packages/a2ui/src/macros/catalogs.ts, ported from A2UI's Python agent SDK at
//! 5ff1b05f: transformers/macros/expander.py, `transform_to_inference_catalog`, `to_catalog`, and the one question
//! `MacroExpander` asks of `CatalogSchemaHelper`: whether a component declares `catalogId` as its own property).
//! Apache-2.0, as the code it ports.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as Json, json};

use super::definition::{MacroDefinition, MacroSchemaOptions};
use crate::catalog::Catalog;
use crate::error::A2uiError;

/// The catalog id of a standalone macro catalog, unless the expander names one.
pub const DEFAULT_MACRO_CATALOG_ID: &str = "https://a2ui.org/catalogs/macros";

const COMPONENTS_KEY: &str = "components";
const STANDARD_CATALOG_ID_DESCRIPTION: &str =
    "The catalog ID for this component, overriding any surface-level default catalogId.";

/// The node a local reference (`#/…`) points at in `doc`.
fn resolve_local<'a>(doc: &'a Map<String, Json>, reference: &str) -> Option<&'a Json> {
    let mut parts = reference[2..].split('/');
    let first = parts.next()?.replace("~1", "/").replace("~0", "~");
    let mut node = doc.get(&first)?;
    for part in parts {
        node = node
            .as_object()?
            .get(&part.replace("~1", "/").replace("~0", "~"))?;
    }
    Some(node)
}

/// The properties a component schema declares: its own, those of its `allOf` and of the local definitions it uses.
fn collect_properties(
    doc: &Map<String, Json>,
    schema: Option<&Json>,
    out: &mut Vec<(String, Json)>,
    seen: &mut HashSet<String>,
) {
    let Some(Json::Object(schema)) = schema else {
        return;
    };
    if let Some(Json::String(r)) = schema.get("$ref")
        && r.starts_with("#/")
        && seen.insert(r.clone())
    {
        collect_properties(doc, resolve_local(doc, r), out, seen);
    }
    if let Some(Json::Object(props)) = schema.get("properties") {
        for (k, v) in props {
            if !out.iter().any(|(n, _)| n == k) {
                out.push((k.clone(), v.clone()));
            }
        }
    }
    if let Some(Json::Array(all_of)) = schema.get("allOf") {
        for sub in all_of {
            collect_properties(doc, Some(sub), out, seen);
        }
    }
}

/// Whether `component` of `doc` (a catalog document) declares a bare `catalogId` property of its own, rather than
/// the `ComponentCommon` envelope field: then a bare `catalogId` on it is an ordinary property, not a catalog override.
pub fn declares_custom_catalog_id(doc: &Map<String, Json>, component: &str) -> bool {
    let Some(Json::Object(components)) = doc.get(COMPONENTS_KEY) else {
        return false;
    };
    let mut props = Vec::new();
    collect_properties(
        doc,
        components.get(component),
        &mut props,
        &mut HashSet::new(),
    );
    match props.iter().find(|(n, _)| n == "catalogId") {
        None => false,
        Some((_, schema)) => {
            schema.get("description").and_then(Json::as_str)
                != Some(STANDARD_CATALOG_ID_DESCRIPTION)
        }
    }
}

/// The component names of a catalog, from its document.
pub fn component_names_of(doc: &Map<String, Json>) -> HashSet<String> {
    match doc.get(COMPONENTS_KEY) {
        Some(Json::Object(c)) => c.keys().cloned().collect(),
        _ => HashSet::new(),
    }
}

fn ref_entry(name: &str) -> Json {
    json!({ "$ref": format!("#/{COMPONENTS_KEY}/{name}") })
}

fn ref_name(entry: &Json) -> &str {
    entry.get("$ref").and_then(Json::as_str).unwrap_or("")
}

fn schema_of(m: &MacroDefinition, is_v10: bool) -> Json {
    Json::Object(m.to_json_schema(&MacroSchemaOptions {
        ref_prefix: None,
        include_component_const: is_v10,
    }))
}

/// A copy of `base` with the macros' component schemas added (and its own components cut to `passthrough`, when it
/// is given), as an inference catalog of the same id and version.
///
/// Fails with a `Catalog` error if a macro has the name of a component `base` keeps.
pub fn augment_catalog(
    base: &Catalog,
    macros: &[&MacroDefinition],
    passthrough: Option<&HashSet<String>>,
    is_v10: bool,
) -> Result<Catalog, A2uiError> {
    let mut doc = base.to_json();
    let mut components = match doc.get(COMPONENTS_KEY) {
        Some(Json::Object(c)) => c.clone(),
        _ => Map::new(),
    };
    let mut defs = match doc.get("$defs") {
        Some(Json::Object(d)) => Some(d.clone()),
        _ => None,
    };
    let any_component = defs
        .as_ref()
        .and_then(|d| d.get("anyComponent"))
        .and_then(Json::as_object)
        .cloned();
    let was_empty_not = any_component.as_ref().is_some_and(|a| {
        a.len() == 1
            && a.get("not")
                .and_then(Json::as_object)
                .is_some_and(Map::is_empty)
    });
    // A document whose component union is neither a `oneOf` list nor `{"not": {}}` admits all its components: writing
    // a union of only the macros would drop the others.
    let mut refs: Option<Vec<Json>> = match any_component.as_ref().and_then(|a| a.get("oneOf")) {
        Some(Json::Array(one_of)) => Some(one_of.clone()),
        _ if was_empty_not && !macros.is_empty() && defs.is_some() => Some(Vec::new()),
        _ => None,
    };

    if let Some(passthrough) = passthrough {
        let pruned: Vec<String> = components
            .keys()
            .filter(|n| !passthrough.contains(*n))
            .cloned()
            .collect();
        components.retain(|n, _| passthrough.contains(n));
        if let Some(r) = refs.as_mut() {
            r.retain(|entry| {
                !pruned
                    .iter()
                    .any(|name| ref_name(entry).ends_with(&format!("/{name}")))
            });
        }
    }

    for m in macros {
        if components.contains_key(&m.name) {
            return Err(A2uiError::Catalog(format!(
                "Macro component '{}' collides with an existing component in the base catalog.",
                m.name
            )));
        }
        components.insert(m.name.clone(), schema_of(m, is_v10));
        let entry = ref_entry(&m.name);
        if let Some(r) = refs.as_mut()
            && !r.iter().any(|x| ref_name(x) == ref_name(&entry))
        {
            r.push(entry);
        }
    }

    if let (Some(d), Some(r)) = (defs.as_mut(), refs) {
        if r.is_empty() {
            d.insert("anyComponent".into(), json!({ "not": {} }));
        } else {
            let mut updated = Map::new();
            updated.insert("oneOf".into(), Json::Array(r));
            let existing = any_component.as_ref().and_then(|a| a.get("discriminator"));
            if is_v10 || existing.is_some() {
                updated.insert(
                    "discriminator".into(),
                    existing
                        .cloned()
                        .unwrap_or_else(|| json!({ "propertyName": "component" })),
                );
            }
            d.insert("anyComponent".into(), Json::Object(updated));
        }
    }
    if let Some(d) = defs {
        doc.insert("$defs".into(), Json::Object(d));
    }
    doc.insert(COMPONENTS_KEY.into(), Json::Object(components));
    Ok(Catalog::from_json(doc, &base.protocol_version, &base.id))
}

/// A standalone catalog of only the macros' component schemas.
pub fn macro_catalog(
    macros: &[&MacroDefinition],
    catalog_id: &str,
    version: &str,
    is_v10: bool,
) -> Catalog {
    let components: Map<String, Json> = macros
        .iter()
        .map(|m| (m.name.clone(), schema_of(m, is_v10)))
        .collect();
    let refs: Vec<Json> = macros.iter().map(|m| ref_entry(&m.name)).collect();
    let defs = if is_v10 {
        let any = if refs.is_empty() {
            json!({ "not": {} })
        } else {
            json!({ "oneOf": refs, "discriminator": { "propertyName": "component" } })
        };
        json!({ "anyComponent": any, "anyFunction": { "not": {} } })
    } else {
        json!({ "anyComponent": if refs.is_empty() { json!({ "not": {} }) } else { json!({ "oneOf": refs }) } })
    };
    let doc = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "protocolVersion": version,
        "catalogId": catalog_id,
        "title": "A2UI Macros Catalog",
        "description": "Standalone catalog of high-level A2UI macro components.",
        COMPONENTS_KEY: components,
        "$defs": defs,
    });
    let Json::Object(doc) = doc else {
        unreachable!("a JSON object literal")
    };
    Catalog::from_json(doc, version, catalog_id)
}

/// A map from catalog id to its component names and document, kept by the expander.
pub(crate) type CatalogDocs = HashMap<String, Map<String, Json>>;
