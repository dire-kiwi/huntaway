//! A2UI catalogs (packages/a2ui/src/catalog.ts, and the part of `@a2ui/web_core`'s `Catalog` the macros use): a
//! catalog is its document (`catalogId`, `protocolVersion`, `components`, `functions`, `$defs`), with its id and
//! version. The basic catalog is the document the published `@a2ui/web_core` 0.15 writes for it
//! (`basicCatalog().toJson()`), recorded by `scripts/fixtures.mjs` into `src/fixtures/basic_catalog.json`.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

/// The basic catalog's id, v1.0.
pub const BASIC_CATALOG_ID: &str =
    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

/// The protocol version the board speaks.
pub const PROTOCOL_VERSION: &str = "1.0";

static BASIC_DOC: LazyLock<Map<String, Value>> =
    LazyLock::new(
        || match serde_json::from_str(include_str!("fixtures/basic_catalog.json")) {
            Ok(Value::Object(doc)) => doc,
            _ => Map::new(),
        },
    );

/// A catalog: its id, protocol version and document.
#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub id: String,
    pub protocol_version: String,
    doc: Map<String, Value>,
}

/// The basic catalog, its components as schemas: what the server checks and teaches.
pub fn basic_catalog() -> Catalog {
    Catalog {
        id: BASIC_CATALOG_ID.to_string(),
        protocol_version: PROTOCOL_VERSION.to_string(),
        doc: BASIC_DOC.clone(),
    }
}

/// A basic component's props schema, by name.
pub fn basic_component(name: &str) -> Option<&'static Value> {
    BASIC_DOC.get("components").and_then(|c| c.get(name))
}

fn obj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

/// The `#/$defs/<name>` references a schema reaches.
fn local_def_refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Array(items) => items.iter().for_each(|i| local_def_refs(i, out)),
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref")
                && let Some(name) = r
                    .strip_prefix("#/$defs/")
                    .or_else(|| r.strip_prefix("#/definitions/"))
            {
                let name = name.split('/').next().unwrap_or(name);
                out.push(name.replace("~1", "/").replace("~0", "~"));
            }
            map.values().for_each(|v| local_def_refs(v, out));
        }
        _ => {}
    }
}

/// The definitions of `defs` that `roots` reach, transitively.
fn reachable_defs(roots: &[&Value], defs: &Map<String, Value>) -> BTreeSet<String> {
    let mut pending = Vec::new();
    roots.iter().for_each(|r| local_def_refs(r, &mut pending));
    let mut reached = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !reached.insert(name.clone()) {
            continue;
        }
        if let Some(def) = defs.get(&name) {
            local_def_refs(def, &mut pending);
        }
    }
    reached
}

const UNION_DEFS: [&str; 2] = ["anyComponent", "anyFunction"];

impl Catalog {
    /// A catalog of `doc` (`Catalog.fromJson`): `catalog_id` and `protocol_version` win over the document's own.
    /// Components that the document's `anyComponent.oneOf` leaves out are dropped, as `fromJson` drops them.
    pub fn from_json(
        mut doc: Map<String, Value>,
        protocol_version: &str,
        catalog_id: &str,
    ) -> Catalog {
        let listed: Option<Vec<String>> =
            obj(obj(doc.get("$defs")).and_then(|d| d.get("anyComponent")))
                .and_then(|a| a.get("oneOf"))
                .and_then(Value::as_array)
                .map(|refs| {
                    refs.iter()
                        .filter_map(|r| {
                            r.get("$ref")?
                                .as_str()?
                                .strip_prefix("#/components/")
                                .map(str::to_string)
                        })
                        .collect()
                });
        if let (Some(listed), Some(Value::Object(components))) = (listed, doc.get_mut("components"))
        {
            components.retain(|name, _| listed.iter().any(|l| l == name));
        }
        Catalog {
            id: catalog_id.to_string(),
            protocol_version: protocol_version.to_string(),
            doc,
        }
    }

    /// Its document (`toJson`), a copy the caller may change.
    pub fn to_json(&self) -> Map<String, Value> {
        self.doc.clone()
    }

    /// Its document, borrowed.
    pub fn doc(&self) -> &Map<String, Value> {
        &self.doc
    }

    /// Its component names, in order.
    pub fn component_names(&self) -> Vec<String> {
        obj(self.doc.get("components"))
            .map(|c| c.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// A component's schema.
    pub fn component(&self, name: &str) -> Option<&Value> {
        obj(self.doc.get("components")).and_then(|c| c.get(name))
    }

    /// The catalog with only the components `keep` names (`withEntries` of them and all its functions): the
    /// `anyComponent` union is written again, and a definition only the dropped components reached goes.
    pub fn with_components(&self, keep: impl Fn(&str) -> bool) -> Catalog {
        let mut doc = self.doc.clone();
        let Some(Value::Object(components)) = doc.get("components").cloned() else {
            return self.clone();
        };
        let kept: Map<String, Value> = components
            .iter()
            .filter(|(n, _)| keep(n))
            .map(|(n, v)| (n.clone(), v.clone()))
            .collect();
        if kept.len() == components.len() {
            return self.clone();
        }
        let functions: Vec<&Value> = match doc.get("functions") {
            Some(Value::Object(f)) => f.values().collect(),
            Some(Value::Array(f)) => f.iter().collect(),
            _ => Vec::new(),
        };
        if let Some(Value::Object(defs)) = doc.get("$defs").cloned() {
            let before: Vec<&Value> = components
                .values()
                .chain(functions.iter().copied())
                .collect();
            let after: Vec<&Value> = kept.values().chain(functions.iter().copied()).collect();
            let reached_before = reachable_defs(&before, &defs);
            let unconditional: Vec<&Value> = defs
                .iter()
                .filter(|(n, _)| !reached_before.contains(*n) && !UNION_DEFS.contains(&n.as_str()))
                .map(|(_, d)| d)
                .collect();
            let reached_after = reachable_defs(&[after, unconditional].concat(), &defs);
            let mut out = Map::new();
            for (name, def) in &defs {
                if name == "anyComponent" {
                    let oneof: Vec<Value> = kept.keys().map(|n| json!({ "$ref": format!("#/components/{}", n.replace('~', "~0").replace('/', "~1")) })).collect();
                    let union = if oneof.is_empty() {
                        json!({ "not": {} })
                    } else {
                        json!({ "oneOf": oneof, "discriminator": { "propertyName": "component" } })
                    };
                    out.insert(name.clone(), union);
                } else if !reached_before.contains(name) || reached_after.contains(name) {
                    out.insert(name.clone(), def.clone());
                }
            }
            doc.insert("$defs".into(), Value::Object(out));
        }
        doc.insert("components".into(), Value::Object(kept));
        Catalog {
            id: self.id.clone(),
            protocol_version: self.protocol_version.clone(),
            doc,
        }
    }

    /// The catalog under another id (`derive({catalogId})`): its components and functions, without what describes
    /// the catalog it came from (`$id`, title, description, instructions).
    pub fn derive(&self, catalog_id: &str) -> Catalog {
        let mut doc = self.doc.clone();
        for key in ["$id", "title", "description", "instructions"] {
            doc.shift_remove(key);
        }
        if doc.contains_key("catalogId") {
            doc.insert("catalogId".into(), Value::String(catalog_id.to_string()));
        }
        Catalog {
            id: catalog_id.to_string(),
            protocol_version: self.protocol_version.clone(),
            doc,
        }
    }
}
