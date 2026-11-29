//! The builder's values (packages/a2ui/src/builder/models.ts, ported from A2UI's Python agent SDK at 5ff1b05f:
//! builder/core/base_node.py, builder/v1_0/models.py and the v1.0 common types models). A [`Value`] is what a node's
//! property, a macro's argument or a model's field holds: JSON, a nested component, or one of the protocol models,
//! which the flattener (`flatten.rs`) writes out as wire JSON. Apache-2.0, as the code it ports.

use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value as Json;

/// An ordered map of builder values, by key (a JSON object's order).
pub type Record = IndexMap<String, Value>;

/// A builder value: JSON, a component (or a reference to one on the surface), or a protocol model.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<Value>),
    Object(Record),
    /// A nested component. One node in two slots is one component, referenced twice: identity is the `Arc`'s.
    Node(Arc<ComponentNode>),
    /// A component already on the surface, by id: never emitted again or namespaced.
    Ref(String),
    Binding(DataBinding),
    Call(FunctionCall),
    ActionEvent(ActionEvent),
    Action(Action),
    CheckRule(CheckRule),
    Accessibility(AccessibilityAttributes),
    DynamicChildList(DynamicChildList),
}

impl Value {
    /// A JSON value as a builder value (objects and arrays element by element).
    pub fn from_json(j: &Json) -> Value {
        match j {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::Number(n) => Value::Number(n.clone()),
            Json::String(s) => Value::String(s.clone()),
            Json::Array(a) => Value::Array(a.iter().map(Value::from_json).collect()),
            Json::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), Value::from_json(v)))
                    .collect(),
            ),
        }
    }

    pub fn str(s: impl Into<String>) -> Value {
        Value::String(s.into())
    }

    pub fn node(n: ComponentNode) -> Value {
        Value::Node(Arc::new(n))
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => n.as_f64(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&Record> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// Whether it is a component or a reference to one (a macro's root).
    pub fn is_root(&self) -> bool {
        matches!(self, Value::Node(_) | Value::Ref(_))
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::String(s.to_string())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::String(s)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}
impl From<i64> for Value {
    fn from(n: i64) -> Value {
        Value::Number(n.into())
    }
}
impl From<f64> for Value {
    fn from(n: f64) -> Value {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}
impl From<Arc<ComponentNode>> for Value {
    fn from(n: Arc<ComponentNode>) -> Value {
        Value::Node(n)
    }
}
impl From<ComponentNode> for Value {
    fn from(n: ComponentNode) -> Value {
        Value::Node(Arc::new(n))
    }
}
impl From<DataBinding> for Value {
    fn from(b: DataBinding) -> Value {
        Value::Binding(b)
    }
}
impl From<FunctionCall> for Value {
    fn from(c: FunctionCall) -> Value {
        Value::Call(c)
    }
}
impl From<Action> for Value {
    fn from(a: Action) -> Value {
        Value::Action(a)
    }
}
impl From<ActionEvent> for Value {
    fn from(a: ActionEvent) -> Value {
        Value::ActionEvent(a)
    }
}
impl From<CheckRule> for Value {
    fn from(c: CheckRule) -> Value {
        Value::CheckRule(c)
    }
}
impl From<AccessibilityAttributes> for Value {
    fn from(a: AccessibilityAttributes) -> Value {
        Value::Accessibility(a)
    }
}
impl From<DynamicChildList> for Value {
    fn from(d: DynamicChildList) -> Value {
        Value::DynamicChildList(d)
    }
}
impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Value {
        Value::Array(v.into_iter().map(Into::into).collect())
    }
}

/// A reference to a value in the data model: `{"@path": path}` on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct DataBinding {
    pub path: String,
}

impl DataBinding {
    pub fn new(path: impl Into<String>) -> DataBinding {
        DataBinding { path: path.into() }
    }
}

/// A call of a catalog function: `{"@call": name, "args": {…}, "catalogId"?}` on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionCall {
    pub call: String,
    pub args: Option<Record>,
    pub catalog_id: Option<String>,
}

impl FunctionCall {
    pub fn new(
        call: impl Into<String>,
        args: Option<Record>,
        catalog_id: Option<String>,
    ) -> FunctionCall {
        FunctionCall {
            call: call.into(),
            args,
            catalog_id,
        }
    }
}

/// The event a button sends the agent.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionEvent {
    pub name: String,
    /// A `DynamicString`: a string, a binding or a call.
    pub user_message: Option<Box<Value>>,
    /// `DynamicValue`s by key.
    pub context: Option<Record>,
}

impl ActionEvent {
    pub fn new(name: impl Into<String>) -> ActionEvent {
        ActionEvent {
            name: name.into(),
            user_message: None,
            context: None,
        }
    }

    pub fn with_context(mut self, context: Record) -> ActionEvent {
        self.context = Some(context);
        self
    }
}

/// What an interaction does: send an agent `event`, or run a `functionCall` (exactly one of them).
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Event(ActionEvent),
    Call(FunctionCall),
}

impl Action {
    /// An action that sends the agent the event `name`.
    pub fn event(name: impl Into<String>) -> Action {
        Action::Event(ActionEvent::new(name))
    }

    /// An action that sends the agent the event `name` with `context`.
    pub fn event_with(name: impl Into<String>, context: Record) -> Action {
        Action::Event(ActionEvent::new(name).with_context(context))
    }
}

/// A check an input component runs: a binding or call that must hold, with an optional message.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckRule {
    /// A [`Value::Binding`] or a [`Value::Call`].
    pub condition: Box<Value>,
    pub message: Option<String>,
}

impl CheckRule {
    pub fn new(condition: impl Into<Value>, message: Option<&str>) -> CheckRule {
        CheckRule {
            condition: Box::new(condition.into()),
            message: message.map(str::to_string),
        }
    }
}

/// Attributes for assistive technologies (`@accessibility` on the wire). Each is a dynamic value; `live` is one of
/// `off`, `polite`, `assertive`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AccessibilityAttributes {
    pub label: Option<Box<Value>>,
    pub description: Option<Box<Value>>,
    pub live: Option<String>,
    pub hidden: Option<Box<Value>>,
}

/// Repeats `template` for each item of the data model array at `path` (`{path, componentId}` on the wire).
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicChildList {
    pub path: String,
    /// A [`Value::Node`] or a [`Value::Ref`].
    pub template: Box<Value>,
}

impl DynamicChildList {
    pub fn new(path: impl Into<String>, template: impl Into<Value>) -> DynamicChildList {
        DynamicChildList {
            path: path.into(),
            template: Box::new(template.into()),
        }
    }
}

/// A component of a builder tree: its name, envelope fields and wire properties (in the order they are written). Its
/// nested components are other nodes, which the flattener emits first and writes here as their ids.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentNode {
    pub component: String,
    /// The component's id; the flattener namespaces it under the tree's prefix (`<prefix>__<id>`).
    pub id: Option<String>,
    /// The catalog the component belongs to (`@catalogId`), overriding the surface's.
    pub catalog_id: Option<String>,
    pub accessibility: Option<AccessibilityAttributes>,
    /// Vendor extensions (`@metadata.extensions`).
    pub extensions: Option<Record>,
    /// The component's own properties, keyed as on the wire.
    pub props: Record,
}

impl ComponentNode {
    pub fn new(component: impl Into<String>, props: Record) -> ComponentNode {
        ComponentNode {
            component: component.into(),
            id: None,
            catalog_id: None,
            accessibility: None,
            extensions: None,
            props,
        }
    }
}

/// A record of builder values from `(key, value)` pairs.
pub fn record<K: Into<String>, V: Into<Value>>(pairs: impl IntoIterator<Item = (K, V)>) -> Record {
    pairs
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect()
}
