//! The part of `@a2ui/web_core` 0.15's `MessageProcessor` that drawing and checking a block go through: the surfaces
//! and their components and data, and the checks a message passes before it changes them (the component's schema, its
//! function calls, its id, cycles between components). What it doesn't do: draw (the UI does that from a [`Surface`]),
//! functions, themes, actions.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::{Map, Value as Json};

use super::facts::{CatalogFacts, FACTS, RefFields};
use super::syntax::{MAX_DEPTH, too_deep};
use super::zod::{format_issues, safe_parse};
use crate::macros::definition::is_valid_uax31_identifier;

/// An error, as the processor words it.
pub type Error = String;

/// A component on a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub ty: String,
    pub catalog: String,
    pub properties: Map<String, Json>,
}

/// A surface: its components and data.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub id: String,
    pub default_catalog: Option<String>,
    pub components: IndexMap<String, Component>,
    pub data: Json,
    pub root_id: String,
}

impl Surface {
    /// The value at a data path (`DataModel.get`).
    pub fn get(&self, path: &str) -> Option<&Json> {
        let segments = parse_path(path).ok()?;
        let mut cur = &self.data;
        for s in segments {
            cur = match cur {
                Json::Array(items) => {
                    items.get(s.parse::<usize>().ok().filter(|_| is_numeric(&s))?)?
                }
                Json::Object(map) => map.get(&s)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    /// Sets (or with `None` removes) the value at a data path (`DataModel.set`).
    pub fn set(&mut self, path: &str, value: Option<Json>) -> Result<(), Error> {
        set_data(&mut self.data, path, value)
    }

    fn child_references(&self, id: &str) -> Vec<(String, String)> {
        let Some(comp) = self.components.get(id) else {
            return Vec::new();
        };
        let refs = FACTS
            .catalog(&comp.catalog)
            .and_then(|c| c.refs.get(&comp.ty));
        component_references(&comp.properties, refs)
    }

    /// `detectCycles`: the ids reached from the root (or, with `all`, from every component in id order).
    fn detect_cycles(&self, root: &str, all: bool) -> Result<HashSet<String>, Error> {
        for id in self.components.keys() {
            for (child, field) in self.child_references(id) {
                if child == *id {
                    return Err(format!(
                        "Circular reference detected: Component '{id}' references itself in field '{field}' (Self-reference detected)"
                    ));
                }
            }
        }
        let mut visited = HashSet::new();
        let mut stack = HashSet::new();
        fn dfs(
            s: &Surface,
            node: &str,
            depth: usize,
            visited: &mut HashSet<String>,
            stack: &mut HashSet<String>,
        ) -> Result<(), Error> {
            if depth > 50 {
                return Err("Global recursion limit exceeded: logical depth > 50".into());
            }
            visited.insert(node.to_string());
            stack.insert(node.to_string());
            for (child, _) in s.child_references(node) {
                if !s.components.contains_key(&child) {
                    continue;
                }
                if !visited.contains(&child) {
                    dfs(s, &child, depth + 1, visited, stack)?;
                } else if stack.contains(&child) {
                    return Err(format!(
                        "Circular reference detected involving component '{child}'"
                    ));
                }
            }
            stack.remove(node);
            Ok(())
        }
        if all {
            let mut ids: Vec<&String> = self.components.keys().collect();
            ids.sort();
            for id in ids {
                if !visited.contains(id) {
                    dfs(self, id, 0, &mut visited, &mut stack)?;
                }
            }
        } else if self.components.contains_key(root) {
            dfs(self, root, 0, &mut visited, &mut stack)?;
        }
        Ok(visited)
    }

    /// `validateTopology` with dangling references and a missing root refused: the components reachable from the root.
    pub(crate) fn strict_topology(&self) -> Result<HashSet<String>, Error> {
        if self.components.is_empty() {
            return Ok(HashSet::new());
        }
        let root = self.root_id.as_str();
        if !self.components.contains_key(root) {
            return Err(format!(
                "Missing root component: No component has id='{root}'"
            ));
        }
        for id in self.components.keys() {
            for (child, field) in self.child_references(id) {
                if !self.components.contains_key(&child) {
                    return Err(format!(
                        "Component '{id}' references non-existent component '{child}' in field '{field}' (Dangling reference '{child}' in component '{id}')"
                    ));
                }
            }
        }
        self.detect_cycles(root, false)
    }
}

/// `getComponentReferences`: each child id a component's properties name, and the field it's in.
fn component_references(
    props: &Map<String, Json>,
    refs: Option<&RefFields>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(refs) = refs else { return out };
    for (key, value) in props {
        if refs.single.contains(key) || refs.list.contains(key) {
            extract_pointers(value, key, refs.nested.get(key), &mut out);
        }
    }
    out
}

fn extract_pointers(
    v: &Json,
    path: &str,
    nested: Option<&Vec<String>>,
    out: &mut Vec<(String, String)>,
) {
    match v {
        Json::String(s) => out.push((s.clone(), path.to_string())),
        Json::Array(items) => items
            .iter()
            .enumerate()
            .for_each(|(i, item)| extract_pointers(item, &format!("{path}[{i}]"), nested, out)),
        Json::Object(obj) => {
            if let Some(Json::String(id)) = obj.get("componentId")
                && (obj.contains_key("path") || obj.contains_key("dataBinding"))
            {
                out.push((id.clone(), format!("{path}.componentId")));
            } else if let Some(keys) = nested.filter(|k| !k.is_empty()) {
                for k in keys {
                    if let Some(sub) = obj.get(k) {
                        extract_pointers(sub, &format!("{path}.{k}"), None, out);
                    }
                }
            } else {
                for (k, sub) in obj {
                    extract_pointers(sub, &format!("{path}.{k}"), None, out);
                }
            }
        }
        _ => {}
    }
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_path(path: &str) -> Result<Vec<String>, Error> {
    path.split('/')
        .filter(|p| !p.is_empty())
        .map(|raw| {
            let seg = raw.replace("~1", "/").replace("~0", "~");
            if matches!(seg.as_str(), "__proto__" | "constructor" | "prototype") {
                return Err(format!("Forbidden path segment '{seg}' in path '{path}'."));
            }
            Ok(seg)
        })
        .collect()
}

const MAX_ARRAY_INDEX: usize = 10000;

fn index_of(seg: &str, path: &str) -> Result<usize, Error> {
    if !is_numeric(seg) {
        return Err(format!(
            "Cannot use non-numeric segment '{seg}' on an array in path '{path}'."
        ));
    }
    let i: usize = seg.parse().unwrap_or(usize::MAX);
    if i > MAX_ARRAY_INDEX {
        return Err(format!(
            "Cannot set path '{path}': array index '{seg}' exceeds maximum supported index ({MAX_ARRAY_INDEX})."
        ));
    }
    Ok(i)
}

fn get_data<'a>(data: &'a Json, segments: &[String]) -> Option<&'a Json> {
    let mut cur = data;
    for s in segments {
        cur = match cur {
            Json::Array(items) => items.get(s.parse::<usize>().ok().filter(|_| is_numeric(s))?)?,
            Json::Object(map) => map.get(s)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// `DataModel.set` (`None` removes; so does null).
fn set_data(data: &mut Json, path: &str, value: Option<Json>) -> Result<(), Error> {
    let mut segments = parse_path(path)?;
    if segments.len() > MAX_DEPTH {
        return Err(format!("Cannot set a path {}.", too_deep()));
    }
    let Some(last) = segments.pop() else {
        *data = match value {
            None | Some(Json::Null) => Json::Object(Map::new()),
            Some(v) => v,
        };
        return Ok(());
    };
    let removes = matches!(value, None | Some(Json::Null));
    let mut full = segments.clone();
    full.push(last.clone());
    if removes && get_data(data, &full).is_none() {
        return Ok(());
    }
    if data.is_null() {
        *data = Json::Object(Map::new());
    } else if !(data.is_object() || data.is_array()) {
        return Err(format!(
            "Cannot set path '{path}': the data model root is a primitive value."
        ));
    }
    let mut cur = data;
    for (i, seg) in segments.iter().enumerate() {
        let next = segments.get(i + 1).unwrap_or(&last);
        let make = |next: &str| -> Result<Json, Error> {
            if is_numeric(next) {
                index_of(next, path)?;
                Ok(Json::Array(Vec::new()))
            } else {
                Ok(Json::Object(Map::new()))
            }
        };
        cur = match cur {
            Json::Array(items) => {
                let idx = index_of(seg, path)?;
                if items
                    .get(idx)
                    .is_some_and(|v| !v.is_null() && !(v.is_object() || v.is_array()))
                {
                    return Err(format!(
                        "Cannot set path '{path}': segment '{seg}' is a primitive value."
                    ));
                }
                while items.len() <= idx {
                    items.push(Json::Null);
                }
                if items[idx].is_null() {
                    items[idx] = make(next)?;
                }
                &mut items[idx]
            }
            Json::Object(map) => {
                if map
                    .get(seg)
                    .is_some_and(|v| !v.is_null() && !(v.is_object() || v.is_array()))
                {
                    return Err(format!(
                        "Cannot set path '{path}': segment '{seg}' is a primitive value."
                    ));
                }
                if map.get(seg).is_none_or(Json::is_null) {
                    map.insert(seg.clone(), make(next)?);
                }
                map.get_mut(seg).expect("just set")
            }
            _ => {
                return Err(format!(
                    "Cannot set path '{path}': segment '{seg}' is a primitive value."
                ));
            }
        };
    }
    match cur {
        Json::Array(items) => {
            let idx = index_of(&last, path)?;
            if removes {
                if idx < items.len() {
                    items[idx] = Json::Null;
                }
            } else {
                while items.len() <= idx {
                    items.push(Json::Null);
                }
                items[idx] = value.unwrap_or(Json::Null);
            }
        }
        Json::Object(map) => {
            if removes {
                map.shift_remove(&last);
            } else {
                map.insert(last, value.unwrap_or(Json::Null));
            }
        }
        _ => {}
    }
    Ok(())
}

/// `RELAXED_PATH_PATTERN`: a JSON Pointer, absolute or relative, whose `~` escapes are `~0` or `~1`.
fn valid_path(p: &str) -> bool {
    let b = p.as_bytes();
    (0..b.len()).all(|i| b[i] != b'~' || matches!(b.get(i + 1), Some(b'0' | b'1')))
}

/// `validateRecursionAndPaths`.
fn check_recursion_and_paths(v: &Json, depth: usize, fn_depth: usize) -> Result<(), Error> {
    if depth > 50 {
        return Err("Global recursion limit exceeded: Depth > 50".into());
    }
    match v {
        Json::Array(items) => items
            .iter()
            .try_for_each(|x| check_recursion_and_paths(x, depth + 1, fn_depth)),
        Json::Object(obj) => {
            for key in ["path", "@path"] {
                if let Some(Json::String(p)) = obj.get(key)
                    && !valid_path(p)
                {
                    return Err(format!("Invalid path syntax: '{p}'"));
                }
            }
            let wrapper = obj.get("functionCall").is_some_and(Json::is_object);
            let bare =
                (obj.contains_key("call") || obj.contains_key("@call")) && obj.contains_key("args");
            if (wrapper || bare) && fn_depth >= 5 {
                return Err("Recursion limit exceeded: functionCall depth > 5".into());
            }
            for (k, x) in obj {
                let deeper = (wrapper && k == "functionCall") || (!wrapper && bare && k == "args");
                check_recursion_and_paths(x, depth + 1, fn_depth + usize::from(deeper))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The processor: its catalogs (by id, as the facts have them) and surfaces.
#[derive(Debug, Clone)]
pub struct Processor {
    catalogs: Vec<String>,
    pub surfaces: IndexMap<String, Surface>,
    /// The parser's validation (`IN_PROGRESS_VALIDATION`): unknown components refused, cycles checked as a batch
    /// goes in. Without it (a renderer's processor), unknown components pass and the graph isn't checked.
    in_progress: bool,
}

const ENVELOPE: [&str; 4] = ["id", "component", "catalogId", "metadata"];

impl Processor {
    pub fn new(catalogs: &[&str], in_progress: bool) -> Processor {
        Processor {
            catalogs: catalogs.iter().map(|s| s.to_string()).collect(),
            surfaces: IndexMap::new(),
            in_progress,
        }
    }

    fn facts(&self, id: &str) -> Option<&'static CatalogFacts> {
        self.catalogs
            .iter()
            .any(|c| c == id)
            .then(|| FACTS.catalog(id))
            .flatten()
    }

    /// Processes one message; its first error.
    pub fn process(&mut self, message: &Json) -> Result<(), Error> {
        if self.in_progress {
            check_recursion_and_paths(message, 0, 0)?;
        }
        let Json::Object(m) = message else {
            return Ok(());
        };
        let version = m
            .get("version")
            .and_then(Json::as_str)
            .unwrap_or("1.0")
            .to_string();
        if let Some(Json::Object(body)) = m.get("createSurface") {
            return self.create_surface(body, &version);
        }
        if let Some(Json::Object(body)) = m.get("deleteSurface") {
            if let Some(Json::String(id)) = body.get("surfaceId") {
                self.surfaces.shift_remove(id);
            }
            return Ok(());
        }
        if let Some(Json::Object(body)) = m.get("updateComponents") {
            let id = body
                .get("surfaceId")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            let components = body
                .get("components")
                .and_then(Json::as_array)
                .cloned()
                .unwrap_or_default();
            return self.update_components(&id, &components);
        }
        if let Some(Json::Object(body)) = m.get("updateDataModel") {
            let Some(id) = body
                .get("surfaceId")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Ok(());
            };
            let Some(surface) = self.surfaces.get_mut(id) else {
                return Err(format!("Surface not found for message: {id}"));
            };
            let path = body.get("path").and_then(Json::as_str).unwrap_or("");
            if !path.is_empty() && (!path.starts_with('/') || !valid_path(path)) {
                return Err(format!(
                    "Invalid path syntax: '{path}' (path must be a valid RFC 6901 JSON Pointer starting with '/')"
                ));
            }
            let path = if path.is_empty() { "/" } else { path };
            return surface.set(path, body.get("value").cloned());
        }
        Ok(())
    }

    fn create_surface(&mut self, body: &Map<String, Json>, version: &str) -> Result<(), Error> {
        let id = body
            .get("surfaceId")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        let catalog = match body.get("catalogId").and_then(Json::as_str) {
            None if version.starts_with('1') => None,
            None => self
                .catalogs
                .first()
                .cloned()
                .map(Some)
                .ok_or_else(|| format!("No default catalog available for surface '{id}'."))?,
            Some(cid) => {
                if self.facts(cid).is_none() {
                    return Err(format!("Catalog not found: {cid}"));
                }
                Some(cid.to_string())
            }
        };
        if self.surfaces.contains_key(&id) {
            return Err(format!("Surface {id} already exists."));
        }
        let data = match body.get("dataModel") {
            Some(Json::Null) | None => Json::Object(Map::new()),
            Some(d) => d.clone(),
        };
        self.surfaces.insert(
            id.clone(),
            Surface {
                id: id.clone(),
                default_catalog: catalog,
                components: IndexMap::new(),
                data,
                root_id: "root".into(),
            },
        );
        if let Some(Json::Array(components)) = body.get("components")
            && !components.is_empty()
        {
            return self.update_components(&id, components);
        }
        Ok(())
    }

    /// The catalog a component of `surface` belongs to (`resolveComponentCatalog`).
    fn component_catalog(
        &self,
        comp: &Map<String, Json>,
        surface: &Surface,
    ) -> Result<String, Error> {
        let id = comp
            .get("id")
            .map(js_string)
            .unwrap_or_else(|| "undefined".into());
        match comp.get("catalogId") {
            Some(Json::String(cid)) => {
                if self.facts(cid).is_none() {
                    return Err(format!("Catalog not found: {cid}"));
                }
                Ok(cid.clone())
            }
            _ => surface.default_catalog.clone().ok_or_else(|| format!("Component '{id}' names no catalogId and surface '{}' has no default catalogId.", surface.id)),
        }
    }

    fn update_components(&mut self, surface_id: &str, components: &[Json]) -> Result<(), Error> {
        let Some(surface) = self.surfaces.get(surface_id) else {
            return Err(format!("Surface not found for message: {surface_id}"));
        };
        let mut seen = HashSet::new();
        let mut batch: Vec<(String, String, String, Map<String, Json>)> = Vec::new();
        for comp in components {
            let Json::Object(comp) = comp else { continue };
            if let Some(Json::String(id)) = comp.get("id")
                && !seen.insert(id.clone())
            {
                return Err(format!("Duplicate component ID: '{id}'"));
            }
            let catalog = self.validate_component(comp, surface)?;
            if let Some(Json::String(id)) = comp.get("id") {
                let ty = match comp.get("component") {
                    Some(Json::String(t)) => t.clone(),
                    _ => surface
                        .components
                        .get(id)
                        .map(|c| c.ty.clone())
                        .unwrap_or_default(),
                };
                let props: Map<String, Json> = comp
                    .iter()
                    .filter(|(k, _)| {
                        !matches!(k.as_str(), "id" | "component" | "catalogId" | "metadata")
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                batch.push((id.clone(), ty, catalog, props));
            }
        }
        if self.in_progress {
            let mut candidate = surface.clone();
            for (id, ty, catalog, props) in &batch {
                if ty.is_empty() {
                    continue;
                }
                candidate.components.insert(
                    id.clone(),
                    Component {
                        ty: ty.clone(),
                        catalog: catalog.clone(),
                        properties: props.clone(),
                    },
                );
            }
            candidate.detect_cycles(&candidate.root_id.clone(), true)?;
        }
        let surface = self.surfaces.get_mut(surface_id).expect("checked above");
        for (id, ty, catalog, props) in batch {
            if ty.is_empty() {
                return Err(format!("Cannot create component {id} without a type."));
            }
            match surface.components.get_mut(&id) {
                Some(existing) if existing.ty == ty && existing.catalog == catalog => {
                    existing.properties = props
                }
                Some(_) => {
                    surface.components.shift_remove(&id);
                    surface.components.insert(
                        id,
                        Component {
                            ty,
                            catalog,
                            properties: props,
                        },
                    );
                }
                None => {
                    surface.components.insert(
                        id,
                        Component {
                            ty,
                            catalog,
                            properties: props,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    /// `validateComponentProperties`: the component's id, its schema, its nested function calls. Its catalog.
    fn validate_component(
        &self,
        comp: &Map<String, Json>,
        surface: &Surface,
    ) -> Result<String, Error> {
        let component = comp
            .get("component")
            .map(js_string)
            .unwrap_or_else(|| "undefined".into());
        let id = match comp.get("id") {
            Some(Json::String(id)) if !id.is_empty() => id.clone(),
            _ => {
                return Err(format!(
                    "Component '{component}' is missing an 'id'; entries require a valid string 'id'."
                ));
            }
        };
        let catalog = self.component_catalog(comp, surface)?;
        if let Some(meta) = comp.get("metadata") {
            let Json::Object(meta) = meta else {
                return Err("Invalid metadata: expected a plain object.".into());
            };
            if let Some(k) = meta.keys().find(|k| *k != "extensions") {
                return Err(format!(
                    "Unexpected property \"{k}\" in metadata; only \"extensions\" is allowed."
                ));
            }
        }
        if !is_valid_uax31_identifier(&id) {
            return Err(format!(
                "Component id '{id}' must be a valid UAX #31 identifier"
            ));
        }
        let existing_type = surface.components.get(&id).map(|c| c.ty.clone());
        let ty = match comp.get("component") {
            Some(Json::String(t)) => t.clone(),
            _ => existing_type
                .ok_or_else(|| format!("Cannot create component {id} without a type."))?,
        };
        let facts = self
            .facts(&catalog)
            .ok_or_else(|| format!("Catalog not found: {catalog}"))?;
        let mut properties: Map<String, Json> = comp
            .iter()
            .filter(|(k, _)| !ENVELOPE.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let Some(&schema) = facts.zod.components.get(&ty) else {
            if self.in_progress {
                return Err(format!(
                    "Unknown component type '{ty}' not found in catalog '{catalog}'."
                ));
            }
            return self
                .validate_nested_functions(&Json::Object(properties), facts, &catalog)
                .map(|_| catalog);
        };
        let known = facts.zod.known_keys.get(&ty).cloned().flatten();
        let knows = |k: &str| {
            known
                .as_ref()
                .is_some_and(|keys| keys.iter().any(|x| x == k))
        };
        if properties.contains_key("accessibility") && !knows("accessibility") {
            let a11y = properties.shift_remove("accessibility");
            if let Err(issues) = safe_parse(FACTS.accessibility, a11y.as_ref()) {
                return Err(format!(
                    "Validation failed for component '{ty}' ({id}): {}",
                    format_issues(&issues)
                ));
            }
            if let Some(a) = &a11y {
                self.validate_nested_functions(a, facts, &catalog)?;
            }
        }
        if let Err(issues) = safe_parse(schema, Some(&Json::Object(properties.clone()))) {
            return Err(format!(
                "Validation failed for component '{ty}' ({id}): {}",
                format_issues(&issues)
            ));
        }
        self.validate_nested_functions(&Json::Object(properties), facts, &catalog)?;
        Ok(catalog)
    }

    /// `validateNestedFunctions`: each `{"@call"}` inside a component's properties, against its function's schema.
    fn validate_nested_functions(
        &self,
        v: &Json,
        facts: &CatalogFacts,
        catalog: &str,
    ) -> Result<(), Error> {
        match v {
            Json::Array(items) => items
                .iter()
                .try_for_each(|x| self.validate_nested_functions(x, facts, catalog)),
            Json::Object(record) => {
                if let Some(k) = record.keys().find(|k| {
                    k.starts_with('@') && !k.starts_with("@@") && *k != "@path" && *k != "@call"
                }) {
                    return Err(format!(
                        "Unrecognized reserved protocol directive '{k}' in v1.0 dynamic object. Reserved keys must be in @path, @call, or escaped with prefix doubling (e.g. '@{k}')."
                    ));
                }
                if let Some(Json::String(name)) = record.get("@call") {
                    match record.get("catalogId") {
                        Some(Json::String(cid)) if cid != catalog => {
                            // A call of another catalog's function: checked against that one.
                            if let Some(other) = self.facts(cid) {
                                self.validate_function(name, record.get("args"), other)?;
                            } else {
                                return Err(format!("Catalog not found: {cid}"));
                            }
                        }
                        Some(Json::String(_)) | None => {
                            self.validate_function(name, record.get("args"), facts)?
                        }
                        Some(_) => {
                            return Err(format!(
                                "Function call '{name}' has a non-string 'catalogId'."
                            ));
                        }
                    }
                }
                record
                    .values()
                    .try_for_each(|x| self.validate_nested_functions(x, facts, catalog))
            }
            _ => Ok(()),
        }
    }

    fn validate_function(
        &self,
        name: &str,
        args: Option<&Json>,
        facts: &CatalogFacts,
    ) -> Result<(), Error> {
        if !is_valid_uax31_identifier(name.strip_prefix('@').unwrap_or(name)) {
            return Err(format!(
                "Function name '{name}' must be a valid UAX #31 identifier"
            ));
        }
        if let Some(a) = args
            && !a.is_null()
            && !a.is_object()
        {
            return Err(format!(
                "Validation failed for function '{name}': Expected object, received {}",
                if a.is_array() { "array" } else { js_type(a) }
            ));
        }
        if let Some(Json::Object(a)) = args {
            if a.len() > 1000 {
                return Err(format!(
                    "Function call '{name}' exceeds maximum allowed arguments count (1000)"
                ));
            }
            for k in a.keys() {
                if !is_valid_uax31_identifier(k) {
                    return Err(format!(
                        "Function argument '{k}' in function '{name}' must be a valid UAX #31 identifier"
                    ));
                }
            }
        }
        let Some(&schema) = facts.zod.functions.get(name) else {
            if self.in_progress && !name.starts_with('@') {
                return Err(format!("Unrecognized function '{name}'"));
            }
            return Ok(());
        };
        let empty = Json::Object(Map::new());
        let args = match args {
            None | Some(Json::Null) => &empty,
            Some(a) => a,
        };
        if let Err(issues) = safe_parse(schema, Some(args)) {
            return Err(format!(
                "Validation failed for function '{name}': {}",
                format_issues(&issues)
            ));
        }
        Ok(())
    }
}

fn js_type(v: &Json) -> &'static str {
    match v {
        Json::Null => "object",
        Json::Bool(_) => "boolean",
        Json::Number(_) => "number",
        Json::String(_) => "string",
        Json::Array(_) | Json::Object(_) => "object",
    }
}

/// JavaScript's `${value}`.
fn js_string(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        Json::Null => "null".into(),
        other => other.to_string(),
    }
}

/// The renderer-state side of the parser (`@a2ui/agent`'s `RendererState`): the processor a thread's blocks are
/// parsed against, which knows which surfaces exist and which components a block changed.
#[derive(Debug, Clone)]
pub struct RendererState {
    pub processor: Processor,
    changed: HashMap<String, Vec<String>>,
}

impl RendererState {
    pub fn new(catalogs: &[&str]) -> RendererState {
        RendererState {
            processor: Processor::new(catalogs, true),
            changed: HashMap::new(),
        }
    }

    /// Applies a block's messages and checks the topology of the surfaces they touched; on an error nothing of the
    /// block stays. The surfaces touched.
    pub fn apply_block(&mut self, messages: &[Json]) -> Result<Vec<String>, Error> {
        let saved = self.clone();
        let result = self.apply_inner(messages);
        if result.is_err() {
            *self = saved;
        }
        result
    }

    fn apply_inner(&mut self, messages: &[Json]) -> Result<Vec<String>, Error> {
        let mut touched: Vec<String> = Vec::new();
        for message in messages {
            let Some((surface_id, _)) = target(message) else {
                self.processor.process(message)?;
                continue;
            };
            let deletes = message.get("deleteSurface").is_some();
            let ids = if deletes {
                Vec::new()
            } else {
                component_ids(message)
            };
            self.processor.process(message)?;
            if deletes {
                self.changed.remove(&surface_id);
            }
            if !ids.is_empty() {
                let changed = self.changed.entry(surface_id.clone()).or_default();
                for id in ids {
                    if !changed.contains(&id) {
                        changed.push(id);
                    }
                }
            }
            if !touched.contains(&surface_id) {
                touched.push(surface_id);
            }
        }
        for surface_id in &touched {
            let Some(surface) = self.processor.surfaces.get(surface_id) else {
                continue;
            };
            if surface.components.is_empty() {
                continue;
            }
            let reachable = surface.strict_topology()?;
            let mut unreachable: Vec<&String> = self
                .changed
                .get(surface_id)
                .map(|c| {
                    c.iter()
                        .filter(|id| {
                            surface.components.contains_key(*id) && !reachable.contains(*id)
                        })
                        .collect()
                })
                .unwrap_or_default();
            unreachable.sort();
            if let Some(first) = unreachable.first() {
                return Err(format!(
                    "Component '{first}' is not reachable from '{}' (Orphaned component '{first}' is not reachable from root)",
                    surface.root_id
                ));
            }
        }
        for surface_id in &touched {
            self.changed.remove(surface_id);
        }
        Ok(touched)
    }
}

/// The surface a message creates or changes, and whether it creates it.
fn target(message: &Json) -> Option<(String, bool)> {
    let actions: Vec<&str> = [
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ]
    .into_iter()
    .filter(|a| message.get(*a).is_some())
    .collect();
    let [action] = actions.as_slice() else {
        return None;
    };
    let id = message
        .get(*action)?
        .get("surfaceId")?
        .as_str()?
        .to_string();
    Some((id, *action == "createSurface"))
}

fn component_ids(message: &Json) -> Vec<String> {
    let mut ids = Vec::new();
    for action in ["createSurface", "updateComponents"] {
        if let Some(Json::Array(components)) = message.get(action).and_then(|b| b.get("components"))
        {
            for c in components {
                if let Some(Json::String(id)) = c.get("id")
                    && !ids.contains(id)
                {
                    ids.push(id.clone());
                }
            }
        }
    }
    ids
}
