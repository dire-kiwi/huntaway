//! The flattener (packages/a2ui/src/builder/flatten.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! builder/core/{id_allocator.py,child.py,flattener.py,tree.py}). Turns a builder tree into the flat component list of
//! an `updateComponents` message, with the same ids as Python: children before their parent, author ids namespaced as
//! `<prefix>__<id>`, the others `<prefix>__<component lowercased>_<n>`. Apache-2.0, as the code it ports.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value as Json};

use super::models::{Action, ComponentNode, Value};

/// A flat wire component: `component`, `id`, then its envelope fields and properties.
pub type WireComponent = Map<String, Json>;

/// Deterministic allocator of scoped component ids.
#[derive(Debug, Clone)]
pub struct IdAllocator {
    pub scope_prefix: String,
    pub existing_ids: HashSet<String>,
    counters: HashMap<String, u64>,
}

impl IdAllocator {
    pub fn new(scope_prefix: &str, existing_ids: impl IntoIterator<Item = String>) -> IdAllocator {
        IdAllocator {
            scope_prefix: scope_prefix.to_string(),
            existing_ids: existing_ids.into_iter().collect(),
            counters: HashMap::new(),
        }
    }

    pub fn allocate(&mut self, component_name: &str, preferred_id: Option<&str>) -> String {
        if let Some(preferred) = preferred_id.filter(|p| !p.is_empty()) {
            let candidate = format!("{}__{preferred}", self.scope_prefix);
            self.existing_ids.insert(candidate.clone());
            return candidate;
        }
        let prefix = component_name.to_lowercase();
        loop {
            let n = self.counters.get(&prefix).copied().unwrap_or(0) + 1;
            self.counters.insert(prefix.clone(), n);
            let candidate = format!("{}__{prefix}_{n}", self.scope_prefix);
            if self.existing_ids.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

/// State of one pass of a two-pass flatten: the scan reserves author ids, the emit pass allocates and writes.
struct Ctx {
    prefix: String,
    allocator: Option<IdAllocator>,
    reserved: HashSet<String>,
    components: Vec<WireComponent>,
    assigned: HashMap<usize, String>,
    visited: HashSet<usize>,
}

impl Ctx {
    fn new(prefix: &str, allocator: Option<IdAllocator>, reserved: HashSet<String>) -> Ctx {
        Ctx {
            prefix: prefix.to_string(),
            allocator,
            reserved,
            components: Vec::new(),
            assigned: HashMap::new(),
            visited: HashSet::new(),
        }
    }
}

fn key(node: &Arc<ComponentNode>) -> usize {
    Arc::as_ptr(node) as usize
}

fn put(out: &mut WireComponent, key: &str, value: Option<&Value>, ctx: &mut Ctx) {
    if let Some(v) = value
        && *v != Value::Null
    {
        out.insert(key.to_string(), serialize_value(v, ctx));
    }
}

/// Writes a property value, emitting the nested components it holds and writing each as its id.
fn serialize_value(value: &Value, ctx: &mut Ctx) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Number(n) => Json::Number(n.clone()),
        Value::String(s) => Json::String(s.clone()),
        Value::Array(items) => Json::Array(items.iter().map(|v| serialize_value(v, ctx)).collect()),
        Value::Object(o) => Json::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), serialize_value(v, ctx)))
                .collect(),
        ),
        Value::Node(n) => Json::String(emit_component(n, ctx)),
        Value::Ref(id) => Json::String(id.clone()),
        Value::Binding(b) => serde_json::json!({ "@path": b.path }),
        Value::Call(c) => {
            let mut out = Map::new();
            out.insert("@call".into(), Json::String(c.call.clone()));
            if let Some(args) = &c.args {
                out.insert(
                    "args".into(),
                    serialize_value(&Value::Object(args.clone()), ctx),
                );
            }
            if let Some(cid) = &c.catalog_id {
                out.insert("catalogId".into(), Json::String(cid.clone()));
            }
            Json::Object(out)
        }
        Value::ActionEvent(e) => {
            let mut out = Map::new();
            out.insert("name".into(), Json::String(e.name.clone()));
            put(&mut out, "userMessage", e.user_message.as_deref(), ctx);
            if let Some(context) = &e.context {
                out.insert(
                    "context".into(),
                    serialize_value(&Value::Object(context.clone()), ctx),
                );
            }
            Json::Object(out)
        }
        Value::Action(a) => {
            let mut out = Map::new();
            match a {
                Action::Event(e) => out.insert(
                    "event".into(),
                    serialize_value(&Value::ActionEvent(e.clone()), ctx),
                ),
                Action::Call(c) => out.insert(
                    "functionCall".into(),
                    serialize_value(&Value::Call(c.clone()), ctx),
                ),
            };
            Json::Object(out)
        }
        Value::CheckRule(r) => {
            let mut out = Map::new();
            out.insert("condition".into(), serialize_value(&r.condition, ctx));
            if let Some(m) = &r.message {
                out.insert("message".into(), Json::String(m.clone()));
            }
            Json::Object(out)
        }
        Value::Accessibility(a) => {
            let mut out = Map::new();
            put(&mut out, "label", a.label.as_deref(), ctx);
            put(&mut out, "description", a.description.as_deref(), ctx);
            if let Some(live) = &a.live {
                out.insert("live".into(), Json::String(live.clone()));
            }
            put(&mut out, "hidden", a.hidden.as_deref(), ctx);
            Json::Object(out)
        }
        Value::DynamicChildList(d) => {
            serde_json::json!({ "path": d.path, "componentId": serialize_value(&d.template, ctx) })
        }
    }
}

/// Writes one component, `component` and `id` first; its descendants are emitted on the way.
fn dump_component(node: &ComponentNode, component_id: &str, ctx: &mut Ctx) -> WireComponent {
    let mut out = Map::new();
    out.insert("component".into(), Json::String(node.component.clone()));
    out.insert("id".into(), Json::String(component_id.to_string()));
    if let Some(cid) = &node.catalog_id {
        out.insert("@catalogId".into(), Json::String(cid.clone()));
    }
    if let Some(a11y) = &node.accessibility {
        out.insert(
            "@accessibility".into(),
            serialize_value(&Value::Accessibility(a11y.clone()), ctx),
        );
    }
    if let Some(ext) = &node.extensions {
        out.insert(
            "@metadata".into(),
            serde_json::json!({ "extensions": serialize_value(&Value::Object(ext.clone()), ctx) }),
        );
    }
    for (k, v) in &node.props {
        if *v != Value::Null {
            out.insert(k.clone(), serialize_value(v, ctx));
        }
    }
    out
}

/// Resolves a node to its wire id, emitting its subtree in the emit pass. Children are emitted before their parent,
/// so the list is in depth-first post-order and every reference points at a component already in it.
fn emit_component(node: &Arc<ComponentNode>, ctx: &mut Ctx) -> String {
    let own = node.id.clone().unwrap_or_default();
    if ctx.allocator.is_none() {
        if !ctx.visited.insert(key(node)) {
            return own;
        }
        if !own.is_empty() {
            // Both the bare and the namespaced form: an author's id is never handed out again.
            ctx.reserved.insert(own.clone());
            ctx.reserved.insert(format!("{}__{own}", ctx.prefix));
        }
        dump_component(node, &own, ctx);
        return own;
    }
    // The same node in two slots is one component, referenced twice.
    if let Some(assigned) = ctx.assigned.get(&key(node)) {
        return assigned.clone();
    }
    let allocated = ctx
        .allocator
        .as_mut()
        .map(|a| a.allocate(&node.component, node.id.as_deref()))
        .unwrap_or_default();
    ctx.assigned.insert(key(node), allocated.clone());
    let dumped = dump_component(node, &allocated, ctx);
    ctx.components.push(dumped);
    allocated
}

/// Flattens a builder tree into post-order wire components: a [`Value::Node`], a [`Value::Ref`] (nothing to emit) or
/// a list of roots, each in its own scope `<rootId>_<index>`. The root takes `root_id` (or its own id, or an allocated
/// one) and the ids under it are prefixed with it.
pub fn flatten_component_tree(root: &Value, root_id: Option<&str>) -> Vec<WireComponent> {
    let root_id = root_id.filter(|r| !r.is_empty());
    match root {
        Value::Array(items) => items
            .iter()
            .enumerate()
            .flat_map(|(i, item)| {
                flatten_component_tree(item, root_id.map(|r| format!("{r}_{i}")).as_deref())
            })
            .collect(),
        Value::Node(node) => flatten_node(node, root_id),
        _ => Vec::new(),
    }
}

/// [`flatten_component_tree`] of one node.
pub fn flatten_node(root: &Arc<ComponentNode>, root_id: Option<&str>) -> Vec<WireComponent> {
    let root_id = root_id.filter(|r| !r.is_empty());
    let prefix = root_id
        .or(root.id.as_deref().filter(|i| !i.is_empty()))
        .unwrap_or("root")
        .to_string();
    // Pass 1: reserve the author's ids so that allocation cannot collide with one.
    let mut scan = Ctx::new(&prefix, None, HashSet::new());
    emit_component(root, &mut scan);
    let mut reserved = scan.reserved;
    if let Some(r) = root_id {
        reserved.insert(r.to_string());
    }
    // Pass 2: allocate and emit.
    let mut allocator = IdAllocator::new(&prefix, reserved.iter().cloned());
    let resolved = match root_id.or(root.id.as_deref().filter(|i| !i.is_empty())) {
        Some(id) => id.to_string(),
        None => allocator.allocate(&root.component, None),
    };
    let mut emit = Ctx::new(&prefix, Some(allocator), reserved);
    emit.assigned.insert(key(root), resolved.clone());
    // The root's descendants are emitted while it is written, so it lands last.
    let payload = dump_component(root, &resolved, &mut emit);
    emit.components.push(payload);
    emit.components
}

/// A root node and an optional surface id, flattened as one tree whose root is `root` (or the node's own id).
#[derive(Debug, Clone)]
pub struct ComponentTree {
    pub root: Arc<ComponentNode>,
    pub surface_id: Option<String>,
}

impl ComponentTree {
    pub fn flatten(&self) -> Vec<WireComponent> {
        flatten_node(
            &self.root,
            Some(
                self.root
                    .id
                    .as_deref()
                    .filter(|i| !i.is_empty())
                    .unwrap_or("root"),
            ),
        )
    }
}
