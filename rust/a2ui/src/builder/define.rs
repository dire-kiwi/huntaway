//! Builders of components (packages/a2ui/src/builder/define.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! builder/v1_0/models.py, `ComponentBuilderNode` and its `catalog_id=` keyword). A builder makes [`ComponentNode`]s
//! of one component from its properties, written in a fixed order with defaults. Apache-2.0, as the code it ports.

use std::sync::Arc;

use super::models::{ComponentNode, Record, Value};

/// The keys of a builder's properties that are the node's envelope rather than wire properties.
const ENVELOPE_KEYS: [&str; 4] = ["id", "catalogId", "accessibility", "extensions"];

/// A builder: makes a node of `component` from its properties and envelope fields.
#[derive(Debug, Clone, Default)]
pub struct ComponentFactory {
    /// The component name.
    pub component: String,
    /// The catalog its nodes belong to (`@catalogId`), unless a node names another.
    pub catalog_id: Option<String>,
    /// The properties in the order they are written; the others follow in the order they are given.
    pub fields: Vec<String>,
    /// Values written when a property is not given.
    pub defaults: Record,
    /// Wire keys for properties written under another name (`checks` is `@checks` in the basic catalog).
    pub wire_keys: Vec<(String, String)>,
}

/// A builder for a component of any catalog (`defineComponent`).
pub fn define_component(
    component: &str,
    catalog_id: Option<&str>,
    fields: &[&str],
) -> ComponentFactory {
    ComponentFactory {
        component: component.to_string(),
        catalog_id: catalog_id.map(str::to_string),
        fields: fields.iter().map(|f| f.to_string()).collect(),
        defaults: Record::new(),
        wire_keys: Vec::new(),
    }
}

impl ComponentFactory {
    pub fn defaults(mut self, defaults: Record) -> ComponentFactory {
        self.defaults = defaults;
        self
    }

    pub fn wire_key(mut self, key: &str, wire: &str) -> ComponentFactory {
        self.wire_keys.push((key.to_string(), wire.to_string()));
        self
    }

    /// A node from `props`, which may hold the envelope fields too: `id` and `catalogId` (strings), `accessibility`
    /// (a [`Value::Accessibility`]) and `extensions` (a [`Value::Object`]). A property given as [`Value::Null`] is
    /// written as not given, as the TypeScript's `undefined`.
    pub fn make(&self, props: Record) -> Arc<ComponentNode> {
        let given: Record = props
            .iter()
            .filter(|(k, v)| !ENVELOPE_KEYS.contains(&k.as_str()) && **v != Value::Null)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut out = Record::new();
        let write = |out: &mut Record, key: &str| {
            let value = given.get(key).or_else(|| self.defaults.get(key));
            let wire = self
                .wire_keys
                .iter()
                .find(|(k, _)| k == key)
                .map_or(key, |(_, w)| w.as_str());
            if let Some(v) = value {
                out.insert(wire.to_string(), v.clone());
            }
        };
        for key in &self.fields {
            write(&mut out, key);
        }
        for key in given.keys() {
            if !self.fields.contains(key) {
                write(&mut out, key);
            }
        }
        for key in self.defaults.keys() {
            if !self.fields.contains(key) && !given.contains_key(key) {
                write(&mut out, key);
            }
        }
        let envelope_str = |k: &str| props.get(k).and_then(Value::as_str).map(str::to_string);
        Arc::new(ComponentNode {
            component: self.component.clone(),
            id: envelope_str("id"),
            catalog_id: envelope_str("catalogId").or_else(|| self.catalog_id.clone()),
            accessibility: match props.get("accessibility") {
                Some(Value::Accessibility(a)) => Some(a.clone()),
                _ => None,
            },
            extensions: match props.get("extensions") {
                Some(Value::Object(e)) => Some(e.clone()),
                _ => None,
            },
            props: out,
        })
    }
}

/// The builders of one catalog: every node they make carries its id (Python's `ComponentBuilderNode, catalog_id=…`).
#[derive(Debug, Clone)]
pub struct CatalogNodes {
    pub catalog_id: String,
}

/// Builders for the components of the catalog `catalog_id`.
pub fn catalog_nodes(catalog_id: &str) -> CatalogNodes {
    CatalogNodes {
        catalog_id: catalog_id.to_string(),
    }
}

impl CatalogNodes {
    pub fn define(&self, component: &str, fields: &[&str]) -> ComponentFactory {
        define_component(component, Some(&self.catalog_id), fields)
    }
}
