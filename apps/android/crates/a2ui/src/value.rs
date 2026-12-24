//! What a component's properties are now: paths and calls resolved against its surface's data.

use serde_json::{Map, Value};

use crate::functions;
use crate::surface::{Component, Data};

/// Where in the data a component's paths start: at the root, or at the item of a list it is drawn for.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub data: &'a Data,
    pub path: &'a str,
}

/// A component to draw inside another, and the item it is drawn for, if it is drawn for one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub id: String,
    pub path: Option<String>,
}

/// A check that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub message: String,
    /// It says so and lets the user go on.
    pub warning: bool,
}

/// What an agent is told of a press.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub name: String,
    pub context: Map<String, Value>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pressed {
    Event(Event),
    Open(String),
}

/// A value as text.
pub fn words(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(n) => match n.as_f64().filter(|_| n.is_f64()) {
            Some(n) if n != 0.0 && !(1e-6..1e21).contains(&n.abs()) => {
                let written = format!("{n:e}");
                if n.abs() >= 1.0 { written.replace('e', "e+") } else { written }
            }
            Some(n) => n.to_string(),
            None => n.to_string(),
        },
        other => other.to_string(),
    }
}

impl<'a> Scope<'a> {
    pub fn root(data: &'a Data) -> Self {
        Scope { data, path: "/" }
    }

    /// The path in the data that a path of a component here means.
    pub fn absolute(&self, path: &str) -> String {
        let base = if self.path.len() > 1 { self.path.trim_end_matches('/') } else { "" };
        match path {
            "" | "." if base.is_empty() => "/".to_string(),
            "" | "." => base.to_string(),
            path if path.starts_with('/') => path.to_string(),
            path => format!("{base}/{path}"),
        }
    }

    /// The place in its list of the item it is drawn for.
    pub(crate) fn index(&self) -> Option<usize> {
        self.path.rsplit('/').find(|s| !s.is_empty())?.parse().ok()
    }

    /// A value with its paths and calls resolved. Nothing for a path to nothing, or a call that gives nothing.
    pub fn resolve(&self, value: &Value) -> Option<Value> {
        match value {
            Value::Array(items) => Some(Value::Array(items.iter().map(|v| self.resolve(v).unwrap_or(Value::Null)).collect())),
            Value::Object(map) => {
                if let Some(path) = bound(value) {
                    return self.data.get(&self.absolute(path)).cloned();
                }
                if let Some(name) = map.get("@call").and_then(Value::as_str) {
                    // One without a catalog, as `formatString` makes of a call in its text, is known in none.
                    if !name.starts_with('@') && !map.contains_key("catalogId") {
                        return None;
                    }
                    return functions::run(name, &self.each(map.get("args")), self);
                }
                Some(Value::Object(map.iter().filter_map(|(k, v)| Some((k.strip_prefix('@').unwrap_or(k).to_string(), self.resolve(v)?))).collect()))
            }
            other => Some(other.clone()),
        }
    }

    fn each(&self, values: Option<&Value>) -> Map<String, Value> {
        values.and_then(Value::as_object).into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), self.resolve(v)?))).collect()
    }

    /// A property as text: empty when there is nothing.
    pub fn text(&self, component: &Component, name: &str) -> String {
        component.props.get(name).and_then(|v| self.resolve(v)).as_ref().map(words).unwrap_or_default()
    }

    /// The path a property is bound to, where what the user does goes.
    pub fn binding(&self, component: &Component, name: &str) -> Option<String> {
        component.props.get(name).and_then(bound).map(|path| self.absolute(path))
    }

    /// What to draw inside: the components a property names, or one for each item of the list it is a template for.
    pub fn children(&self, value: &Value) -> Vec<Child> {
        match value {
            Value::String(id) => vec![Child { id: id.clone(), path: None }],
            Value::Array(ids) => ids.iter().filter_map(Value::as_str).map(|id| Child { id: id.to_string(), path: None }).collect(),
            Value::Object(template) => {
                let of = |key: &str| template.get(key).and_then(Value::as_str);
                let (Some(id), Some(path)) = (of("componentId"), of("path")) else { return Vec::new() };
                let list = self.absolute(path);
                let count = self.data.get(&list).and_then(Value::as_array).map_or(0, Vec::len);
                (0..count).map(|i| Child { id: id.to_string(), path: Some(format!("{}/{i}", list.trim_end_matches('/'))) }).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The component's checks that fail.
    pub fn problems(&self, component: &Component) -> Vec<Problem> {
        let rules = component.props.get("checks").and_then(Value::as_array);
        rules.into_iter().flatten().filter_map(|rule| self.problem(rule)).collect()
    }

    fn problem(&self, rule: &Value) -> Option<Problem> {
        let condition = &rule["condition"];
        let said = rule["message"].as_str().map(str::to_string);
        let found = self.resolve(condition).unwrap_or(Value::Null);
        let Some(valid) = found.get("valid") else {
            return (!truthy(&found)).then(|| Problem { message: said.unwrap_or_else(|| "Validation failed".to_string()), warning: false });
        };
        if truthy(valid) {
            return None;
        }
        // Words the agent sends with an answer in the data say more than those it wrote with the component.
        let own = found.get("message").filter(|m| !m.is_null()).map(words);
        let message = if bound(condition).is_some() { own.or(said) } else { said.or(own) };
        Some(Problem {
            message: message.unwrap_or_else(|| "Validation failed".to_string()),
            warning: matches!(found["severity"].as_str(), Some("warning" | "info")),
        })
    }

    /// What a press on a component with this action does.
    pub fn press(&self, action: &Value) -> Option<Pressed> {
        if let Some(event) = action.get("event") {
            let name = event["name"].as_str().filter(|n| !n.is_empty())?.to_string();
            let message = match event.get("userMessage") {
                Some(said) => Some(self.resolve(said)?.as_str()?.to_string()),
                None => None,
            };
            return Some(Pressed::Event(Event { name, context: self.each(event.get("context")), message }));
        }
        let call = &action["functionCall"];
        let url = self.resolve(call["args"].get("url")?)?.as_str()?.to_string();
        (call["@call"] == "openUrl" && functions::openable(&url)).then_some(Pressed::Open(url))
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(on) => *on,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// The path a value is, when it is one.
fn bound(value: &Value) -> Option<&str> {
    value.get("@path")?.as_str().filter(|_| value.get("componentId").is_none())
}
