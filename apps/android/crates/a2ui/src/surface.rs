//! Surfaces: their components and data, and the messages that change them.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::catalog::{self, Holds};
use crate::compile::{LONGEST_PATH, index_of, too_long};
use crate::validate;

type Result<T> = std::result::Result<T, String>;

const DEEPEST: usize = 50;
const LAST_INDEX: usize = 10_000;

/// A component as the agent wrote it (or a macro made it): its properties with the paths and calls in them.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    pub id: String,
    /// `Text`, `Row`…
    pub kind: String,
    pub catalog: String,
    pub props: Map<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct Surface {
    pub id: String,
    pub components: IndexMap<String, Component>,
    pub data: Data,
}

/// What a surface's components are bound to: what the agent sent, and what the user typed and picked since.
#[derive(Clone, Debug, PartialEq)]
pub struct Data(Value);

impl Default for Data {
    fn default() -> Self {
        Data(Value::Object(Map::new()))
    }
}

/// The segments of a JSON pointer. A pointer that ends in a slash, or has two together, means the one without.
fn segments(path: &str) -> Vec<String> {
    path.split('/').filter(|s| !s.is_empty()).map(|s| s.replace("~1", "/").replace("~0", "~")).collect()
}

impl Data {
    pub fn all(&self) -> &Value {
        &self.0
    }

    pub fn get(&self, path: &str) -> Option<&Value> {
        segments(path).iter().try_fold(&self.0, |at, segment| match at {
            Value::Array(items) => items.get(index_of(segment)?),
            Value::Object(map) => map.get(segment),
            _ => None,
        })
    }

    /// Puts a value at a path, making what leads there. `None` (and null) takes it away.
    pub fn set(&mut self, path: &str, value: Option<Value>) -> Result<()> {
        let value = value.filter(|v| !v.is_null());
        let mut keys = segments(path);
        if keys.len() > LONGEST_PATH {
            return Err(too_long(path));
        }
        let Some(last) = keys.pop() else {
            self.0 = value.unwrap_or_else(|| json!({}));
            return Ok(());
        };
        if value.is_none() && self.get(path).is_none() {
            return Ok(());
        }
        if self.0.is_null() {
            self.0 = json!({});
        } else if !self.0.is_object() && !self.0.is_array() {
            return Err(format!("Cannot set path '{path}': the data model root is a primitive value."));
        }
        let mut at = &mut self.0;
        for (i, key) in keys.iter().enumerate() {
            at = place(at, key, path)?;
            match at {
                Value::Null => *at = if index_of(keys.get(i + 1).unwrap_or(&last)).is_some() { json!([]) } else { json!({}) },
                Value::Array(_) | Value::Object(_) => {}
                _ => return Err(format!("Cannot set path '{path}': segment '{key}' is a primitive value.")),
            }
        }
        match (value, at) {
            (None, Value::Object(map)) => {
                map.shift_remove(&last);
            }
            (value, at) => *place(at, &last, path)? = value.unwrap_or(Value::Null),
        }
        Ok(())
    }
}

/// The place a segment names in a list or a map, made when it isn't there.
fn place<'v>(at: &'v mut Value, key: &str, path: &str) -> Result<&'v mut Value> {
    match at {
        Value::Array(items) => {
            let Some(index) = index_of(key) else {
                return Err(format!("Cannot use non-numeric segment '{key}' on an array in path '{path}'."));
            };
            if index > LAST_INDEX {
                return Err(format!("Cannot set path '{path}': array index '{key}' exceeds maximum supported index ({LAST_INDEX})."));
            }
            if items.len() <= index {
                items.resize(index + 1, Value::Null);
            }
            Ok(&mut items[index])
        }
        Value::Object(map) => Ok(map.entry(key).or_insert(Value::Null)),
        _ => Err(format!("Cannot set path '{path}'.")),
    }
}

/// The ids in a value, each with where it stands.
fn ids(value: &Value, at: &str, nested: &[String], out: &mut Vec<(String, String)>) {
    match value {
        Value::String(id) => out.push((id.clone(), at.to_string())),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                ids(item, &format!("{at}[{i}]"), nested, out);
            }
        }
        Value::Object(map) => match map.get("componentId").and_then(Value::as_str) {
            Some(id) if map.contains_key("path") => out.push((id.to_string(), format!("{at}.componentId"))),
            _ => {
                for key in nested {
                    if let Some(inner) = map.get(key) {
                        ids(inner, &format!("{at}.{key}"), &[], out);
                    }
                }
            }
        },
        _ => {}
    }
}

impl Component {
    /// The components it is drawn around, each with the property that names it.
    fn children(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let Some(kind) = catalog::find(&self.catalog).and_then(|c| c.components.get(&self.kind)) else { return out };
        for (name, value) in &self.props {
            let Some(schema) = kind.props.get(name) else { continue };
            let nested: Vec<String> = match schema["items"]["properties"].as_object() {
                Some(props) => props.iter().filter(|(_, s)| matches!(catalog::holds(s), Holds::Child | Holds::Children)).map(|(k, _)| k.clone()).collect(),
                None => Vec::new(),
            };
            if matches!(catalog::holds(schema), Holds::Child | Holds::Children) || !nested.is_empty() {
                ids(value, name, &nested, &mut out);
            }
        }
        out
    }
}

/// The components in reach of `from`, or why there is no end to them.
fn reach(components: &IndexMap<String, Component>, from: &[&str]) -> Result<HashSet<String>> {
    fn go(components: &IndexMap<String, Component>, id: &str, depth: usize, seen: &mut HashSet<String>, within: &mut Vec<String>) -> Result<()> {
        if depth > DEEPEST {
            return Err(format!("Global recursion limit exceeded: logical depth > {DEEPEST}"));
        }
        seen.insert(id.to_string());
        within.push(id.to_string());
        for (child, _) in components.get(id).map(Component::children).unwrap_or_default() {
            if !components.contains_key(&child) {
                continue;
            }
            if !seen.contains(&child) {
                go(components, &child, depth + 1, seen, within)?;
            } else if within.contains(&child) {
                return Err(format!("Circular reference detected involving component '{child}'"));
            }
        }
        within.pop();
        Ok(())
    }
    for component in components.values() {
        if let Some((_, field)) = component.children().into_iter().find(|(child, _)| *child == component.id) {
            return Err(format!("Circular reference detected: Component '{}' references itself in field '{field}' (Self-reference detected)", component.id));
        }
    }
    let mut seen = HashSet::new();
    for id in from {
        if components.contains_key(*id) && !seen.contains(*id) {
            go(components, id, 0, &mut seen, &mut Vec::new())?;
        }
    }
    Ok(seen)
}

/// The surfaces there are, by id.
#[derive(Clone, Debug, Default)]
pub struct Board(pub IndexMap<String, Surface>);

impl Board {
    /// Applies a block's messages as they are written, all of them or none.
    pub fn check(&mut self, messages: &[Value]) -> Result<()> {
        let mut next = self.clone();
        let mut changed: IndexMap<String, HashSet<String>> = IndexMap::new();
        for message in messages {
            validate::bounds(message)?;
            next.message(message, true, &mut changed)?;
        }
        for (surface, changed) in changed {
            if let Some(surface) = next.0.get(&surface).filter(|s| !s.components.is_empty()) {
                surface.whole(&changed)?;
            }
        }
        *self = next;
        Ok(())
    }

    /// Applies messages that were checked, as they are drawn. The first thing that couldn't be is said.
    pub fn draw(&mut self, messages: &[Value]) -> Result<()> {
        let mut said = Ok(());
        for message in messages {
            let done = self.message(message, false, &mut IndexMap::new());
            said = said.and(done);
        }
        said
    }

    fn message(&mut self, message: &Value, checks: bool, changed: &mut IndexMap<String, HashSet<String>>) -> Result<()> {
        let id = |body: &Value| body["surfaceId"].as_str().unwrap_or_default().to_string();
        let none = |id: &str| format!("Surface not found for message: {id}");
        if let Some(body) = message.get("createSurface") {
            let id = id(body);
            if self.0.contains_key(&id) {
                return Err(format!("Surface {id} already exists."));
            }
            let mut surface = Surface { id: id.clone(), ..Surface::default() };
            surface.data.set("/", body.get("dataModel").cloned())?;
            surface.update(&body["components"], checks, changed)?;
            self.0.insert(id, surface);
        } else if let Some(body) = message.get("updateComponents") {
            let id = id(body);
            self.0.get_mut(&id).ok_or_else(|| none(&id))?.update(&body["components"], checks, changed)?;
        } else if let Some(body) = message.get("updateDataModel") {
            let id = id(body);
            let surface = self.0.get_mut(&id).ok_or_else(|| none(&id))?;
            surface.data.set(body["path"].as_str().unwrap_or("/"), body.get("value").cloned())?;
        } else if let Some(body) = message.get("deleteSurface") {
            let id = id(body);
            self.0.shift_remove(&id);
            changed.shift_remove(&id);
        }
        Ok(())
    }
}

impl Surface {
    pub fn component(&self, id: &str) -> Option<&Component> {
        self.components.get(id)
    }

    fn update(&mut self, components: &Value, checks: bool, changed: &mut IndexMap<String, HashSet<String>>) -> Result<()> {
        let given = components.as_array().map(Vec::as_slice).unwrap_or_default();
        if checks {
            let mut seen = HashSet::new();
            for component in given {
                let id = component["id"].as_str().unwrap_or_default();
                if !seen.insert(id) {
                    return Err(format!("Duplicate component ID: '{id}'"));
                }
                validate::component(component)?;
            }
        }
        for component in given {
            let Value::Object(mut props) = component.clone() else { continue };
            let mut take = |key: &str| props.shift_remove(key).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            let (id, kind, catalog) = (take("id"), take("component"), take("catalogId"));
            props.shift_remove("metadata");
            // One that becomes another kind is a new one, after the others.
            if self.components.get(&id).is_some_and(|had| had.kind != kind || had.catalog != catalog) {
                self.components.shift_remove(&id);
            }
            changed.entry(self.id.clone()).or_default().insert(id.clone());
            self.components.insert(id.clone(), Component { id, kind, catalog, props });
        }
        if checks {
            let mut all: Vec<&str> = self.components.keys().map(String::as_str).collect();
            all.sort_unstable();
            reach(&self.components, &all)?;
        }
        Ok(())
    }

    /// Whether it can be drawn from its root down, with everything that changed in it.
    fn whole(&self, changed: &HashSet<String>) -> Result<()> {
        if !self.components.contains_key("root") {
            return Err("Missing root component: No component has id='root'".to_string());
        }
        for component in self.components.values() {
            if let Some((child, field)) = component.children().into_iter().find(|(child, _)| !self.components.contains_key(child)) {
                let id = &component.id;
                return Err(format!(
                    "Component '{id}' references non-existent component '{child}' in field '{field}' (Dangling reference '{child}' in component '{id}')"
                ));
            }
        }
        let seen = reach(&self.components, &["root"])?;
        match changed.iter().filter(|id| self.components.contains_key(*id) && !seen.contains(*id)).min() {
            Some(lost) => Err(format!("Component '{lost}' is not reachable from 'root' (Orphaned component '{lost}' is not reachable from root)")),
            None => Ok(()),
        }
    }
}
