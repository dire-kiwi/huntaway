//! Express to A2UI's messages: `createSurface`, `updateComponents`, `updateDataModel`, `deleteSurface`.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::catalog::{self, Catalog, Holds, Kind, VERSION};
use crate::syntax::{self, Call, DEEPEST, Node, Statement, number};

type Result<T> = std::result::Result<T, String>;
type Symbols = IndexMap<String, Node>;

const NO_ROOT: &str = "Root target 'root' is not defined.";
/// The longest list a data path makes.
const LAST_INDEX: usize = 10_000;
/// How many values a surface may be written with, each variable counted as what it stands for wherever it is used.
const MOST: usize = 100_000;

/// What a block says, as messages. A block that names no surface is drawn on `surface`.
pub fn compile(source: &str, surface: &str) -> Result<Vec<Value>> {
    let statements = syntax::parse(source).map_err(|f| {
        let what = format!("Syntax error at line {}:{}: {} (line {})", f.line, f.column, f.message, f.line);
        let told = if f.lexer { what } else { format!("Failed to parse expression: {what}") };
        format!("{told} - Line {}, Col {}", f.line, f.column)
    })?;
    let units = units(statements, surface)?;
    if units.is_empty() {
        return Err(NO_ROOT.to_string());
    }
    let mut out = Vec::new();
    let mut compiler = Compiler::default();
    let mut scope: Option<Sheet> = None;
    for unit in units {
        match unit {
            Unit::Delete(id) => out.push(json!({ "version": VERSION, "deleteSurface": { "surfaceId": id } })),
            Unit::Call(call) => out.push(compiler.standalone(&call, scope.as_ref())?),
            Unit::Sheet(sheet) => {
                out.extend(compiler.sheet(&sheet)?);
                scope = Some(sheet);
            }
        }
    }
    Ok(out)
}

/// The statements of one surface.
struct Sheet {
    surface: String,
    send_data: Option<bool>,
    update: bool,
    extensions: Option<Node>,
    symbols: Symbols,
    /// Values put in the data, by path (with its dollar).
    data: IndexMap<String, Node>,
}

enum Unit {
    Sheet(Sheet),
    Delete(String),
    Call(Call),
}

fn units(statements: Vec<Statement>, surface: &str) -> Result<Vec<Unit>> {
    let mut units: Vec<Unit> = Vec::new();
    let mut at: Option<usize> = None;
    for statement in statements {
        match statement {
            Statement::Value(Node::Call(call)) if call.name == "surface" => {
                at = Some(units.len());
                units.push(Unit::Sheet(surface_call(&call)?));
            }
            Statement::Value(Node::Call(call)) if call.name == "deleteSurface" => {
                let id = match (call.args.first(), call.named.get("surfaceId")) {
                    (Some(Node::Text(id)), _) | (_, Some(Node::Text(id))) => id.clone(),
                    _ => return Err("deleteSurface() requires the id of the surface to delete.".to_string()),
                };
                units.push(Unit::Delete(id));
            }
            Statement::Value(Node::Call(call)) => units.push(Unit::Call(call)),
            Statement::Value(_) => {}
            Statement::Assign(target, value) => {
                let index = *at.get_or_insert_with(|| {
                    units.push(Unit::Sheet(Sheet {
                        surface: surface.to_string(),
                        send_data: None,
                        update: false,
                        extensions: None,
                        symbols: Symbols::new(),
                        data: IndexMap::new(),
                    }));
                    units.len() - 1
                });
                let Some(Unit::Sheet(sheet)) = units.get_mut(index) else { continue };
                if target.starts_with('$') {
                    // The last one written holds, at its place.
                    sheet.data.shift_remove(&target);
                    sheet.data.insert(target, value);
                } else {
                    sheet.symbols.insert(target, value);
                }
            }
        }
    }
    Ok(units)
}

fn surface_call(call: &Call) -> Result<Sheet> {
    let id = match call.args.as_slice() {
        [] => return Err("surface() requires at least 1 argument: surface(\"surface_id\").".to_string()),
        [_, _, _, ..] => return Err("surface() takes at most 2 positional arguments: surface(id) or surface(id, catalogId).".to_string()),
        [Node::Text(id), ..] => id.clone(),
        _ => return Err("The first argument to surface() must be a string literal.".to_string()),
    };
    let mut catalog = String::new();
    if let Some(second) = call.args.get(1) {
        if call.named.contains_key("catalogId") {
            return Err("Duplicate catalogId in surface(): specified both positionally and as a keyword argument.".to_string());
        }
        let Node::Text(named) = second else { return Err("The second argument to surface() must be a catalog ID string.".to_string()) };
        catalog.clone_from(named);
    }
    let mut sheet = Sheet { surface: id, send_data: None, update: false, extensions: None, symbols: Symbols::new(), data: IndexMap::new() };
    for (key, value) in &call.named {
        match (key.as_str(), value) {
            ("catalogId", Node::Text(named)) => catalog.clone_from(named),
            ("catalogId", _) => return Err("The catalogId argument to surface() must be a string.".to_string()),
            ("sendDataModel", Node::Bool(on)) => sheet.send_data = Some(*on),
            ("update", Node::Bool(on)) => sheet.update = *on,
            ("sendDataModel" | "update", _) => return Err(format!("The {key} argument to surface() must be a boolean.")),
            ("extensions", value) => sheet.extensions = Some(value.clone()),
            _ => return Err(format!("Unknown keyword argument '{key}' in surface().")),
        }
    }
    if sheet.update && sheet.extensions.is_some() {
        return Err("surface() with update=true does not accept extensions.".to_string());
    }
    if !catalog.is_empty() {
        return Err(format!(
            "surface() names catalog '{catalog}', but a surface names no catalog when several catalogs are active. Component and function names resolve across the active catalogs, or take catalogId=\"...\" when shared."
        ));
    }
    Ok(sheet)
}

/// What is in reach while a surface's values are compiled.
struct Reach<'a> {
    symbols: &'a Symbols,
    /// The variables that are components, with their ids.
    ids: &'a IndexMap<String, String>,
}

/// Where a value stands: what its schema says, and what may be written there.
#[derive(Clone, Default)]
struct Slot {
    schema: Option<Value>,
    action: bool,
    /// A name that nothing defines (yet) stays, as the id of a component.
    child: bool,
    children: bool,
    /// The component and property an inline component takes its id from, and the place in its list.
    inline: Option<(String, String, Option<usize>)>,
}

#[derive(Default)]
struct Compiler {
    /// Components written inside others, after the ones with names.
    extra: Vec<Value>,
    generated: HashSet<String>,
    inlines: usize,
    calls: usize,
    /// The paths the properties of the component at hand are bound to, for its checks.
    bound: IndexMap<String, String>,
    resolving: HashSet<String>,
}

const WORDS_OF_ITS_OWN: [&str; 4] = ["Event", "_template", "surface", "deleteSurface"];

impl Compiler {
    fn sheet(&mut self, sheet: &Sheet) -> Result<Vec<Value>> {
        self.generated.clear();
        let ids = component_ids(&sheet.symbols)?;
        let reach = Reach { symbols: &sheet.symbols, ids: &ids };
        let drawn = sheet.symbols.iter().filter(|(name, _)| ids.contains_key(*name)).map(|(_, node)| node);
        measured(drawn.chain(sheet.data.values()).chain(&sheet.extensions), &reach)?;
        let mut components = Vec::new();
        for (name, node) in &sheet.symbols {
            if let Node::Call(call) = node
                && let Some(component) = self.component(name, call, &reach)?
            {
                components.push(component);
            }
        }
        components.append(&mut self.extra);
        let update = |components: Vec<Value>| json!({ "version": VERSION, "updateComponents": { "surfaceId": sheet.surface, "components": components } });
        if sheet.update || !components.iter().any(|c| c["id"] == "root") {
            if sheet.extensions.is_some() {
                return Err("surface() extensions require a surface-creating scope with a root component.".to_string());
            }
            let mut out = Vec::new();
            for (path, node) in &sheet.data {
                let value = self.value(node, &reach, &Slot::default())?;
                let pointer = format!("/{}", strip(path));
                if pointer == "/" && !value.is_object() {
                    return Err("Cannot assign a non-map value to the root data path '$/'.".to_string());
                }
                out.push(json!({ "version": VERSION, "updateDataModel": { "surfaceId": sheet.surface, "path": pointer, "value": value } }));
            }
            if !components.is_empty() {
                out.insert(0, update(components));
            }
            return if out.is_empty() { Err(NO_ROOT.to_string()) } else { Ok(out) };
        }
        let mut data = Value::Object(Map::new());
        for (path, node) in &sheet.data {
            let value = self.value(node, &reach, &Slot::default())?;
            set_path(&mut data, path, value)?;
        }
        let mut body = Map::new();
        body.insert("surfaceId".into(), json!(sheet.surface));
        if let Some(on) = sheet.send_data {
            body.insert("sendDataModel".into(), json!(on));
        }
        body.insert("components".into(), json!(components));
        if data.as_object().is_some_and(|d| !d.is_empty()) {
            body.insert("dataModel".into(), data);
        }
        if let Some(extensions) = &sheet.extensions {
            let extensions = self.extensions(extensions, &reach, &format!("surface '{}'", sheet.surface))?;
            body.insert("metadata".into(), json!({ "extensions": extensions }));
        }
        Ok(vec![json!({ "version": VERSION, "createSurface": body })])
    }

    fn standalone(&mut self, call: &Call, scope: Option<&Sheet>) -> Result<Value> {
        self.calls += 1;
        let (none, ids) = (Symbols::new(), IndexMap::new());
        let reach = Reach { symbols: scope.map_or(&none, |s| &s.symbols), ids: &ids };
        measured(call.args.iter().chain(call.named.values()), &reach)?;
        let mut call = call.clone();
        let id = match call.named.shift_remove("functionCallId") {
            None => format!("call_{}", self.calls),
            Some(Node::Text(id)) if !id.is_empty() => id,
            Some(_) => return Err(format!("functionCallId on function '{}' must be a non-empty string.", call.name)),
        };
        let made = self.function(&call, &reach, false)?;
        let called = json!({ "catalogId": made["catalogId"], "@call": made["@call"], "args": made["args"] });
        Ok(json!({ "version": VERSION, "callRendererFunction": { "functionCallId": id, "callFunction": called } }))
    }

    /// The variable's value, through the variables it stands for.
    fn followed<'a>(&self, node: &'a Node, reach: &Reach<'a>) -> Result<&'a Node> {
        let (mut node, mut seen) = (node, HashSet::new());
        while let Node::Variable(name) = node {
            if !seen.insert(name) {
                return Err(format!("Variable '{name}' refers to itself through its own value."));
            }
            node = reach.symbols.get(name).ok_or_else(|| format!("Undefined variable '{name}'."))?;
        }
        Ok(node)
    }

    fn extensions(&mut self, node: &Node, reach: &Reach, subject: &str) -> Result<Value> {
        if !matches!(self.followed(node, reach)?, Node::Map(_)) {
            return Err(format!("extensions on {subject} must be a map."));
        }
        self.plain(node, reach, subject)?;
        let value = self.value(node, reach, &Slot::default())?;
        for key in value.as_object().into_iter().flat_map(Map::keys) {
            if !catalog::is_name(key) {
                return Err(format!("Extension key '{key}' on {subject} is not a valid UAX 31 identifier."));
            }
        }
        Ok(value)
    }

    /// Extensions hold data and function calls only.
    fn plain(&self, node: &Node, reach: &Reach, subject: &str) -> Result<()> {
        match self.followed(node, reach)? {
            Node::Map(entries) => entries.values().try_for_each(|v| self.plain(v, reach, subject)),
            Node::List(items) => items.iter().try_for_each(|v| self.plain(v, reach, subject)),
            Node::Call(call) => {
                if defines(call) {
                    return Err(format!("extensions on {subject} cannot contain component '{}'.", call.name));
                }
                if !call.named.contains_key("catalogId") && WORDS_OF_ITS_OWN.contains(&call.name.as_str()) {
                    return Err(format!("extensions on {subject} cannot contain '{}()'.", call.name));
                }
                call.args.iter().chain(call.named.values()).try_for_each(|v| self.plain(v, reach, subject))
            }
            _ => Ok(()),
        }
    }

    /// A call that makes a component, or `None` for one that is a value (a function, an event).
    fn component(&mut self, variable: &str, call: &Call, reach: &Reach) -> Result<Option<Value>> {
        let name = call.name.as_str();
        let mut named = call.named.clone();
        let catalog_id = named.shift_remove("catalogId");
        let given = id_of(name, named.shift_remove("id").as_ref())?;
        if !defines(call) && ((catalog_id.is_none() && WORDS_OF_ITS_OWN.contains(&name)) || function_of(name, catalog_id.as_ref())) {
            return Ok(None);
        }
        let from = resolve(true, name, catalog_id.as_ref())?;
        let kind = &from.components[name];
        let id = given.or_else(|| reach.ids.get(variable).cloned()).unwrap_or_else(|| variable.to_string());
        let mut out = Map::new();
        out.insert("id".into(), json!(id));
        out.insert("component".into(), json!(name));
        out.insert("catalogId".into(), json!(from.id));
        if let Some(extensions) = named.shift_remove("extensions") {
            let extensions = self.extensions(&extensions, reach, &format!("component '{name}'"))?;
            out.insert("metadata".into(), json!({ "extensions": extensions }));
        }

        let mut checks: Vec<Node> = Vec::new();
        let mut given: Vec<(String, Node)> = Vec::new();
        let positional: Vec<&Node> = call.args.iter().filter(|a| !take_checks(a, &mut checks)).collect();
        placed(name, &id, kind, &positional, &named, &mut given)?;
        for (key, value) in named {
            if !take_checks(&value, &mut checks) {
                given.push((key, value));
            }
        }

        let mut seen: HashSet<String> = HashSet::new();
        let mut bound = IndexMap::new();
        for (prop, node) in given {
            let Some(schema) = kind.props.get(&prop) else {
                return Err(format!("Property '{prop}' is not a valid property of component '{name}'."));
            };
            if !seen.insert(prop.clone()) {
                return Err(format!("Property '{prop}' of component '{name}' was provided multiple times."));
            }
            if node == Node::Skipped {
                out.insert(prop, Value::Null);
                continue;
            }
            let holds = catalog::holds(schema);
            let slot = Slot {
                schema: Some(schema.clone()),
                action: holds == Holds::Action,
                child: holds == Holds::Child,
                children: holds == Holds::Children && matches!(node, Node::List(_)),
                inline: Some((id.clone(), prop.clone(), None)),
            };
            let mut value = self.value(&node, reach, &slot)?;
            if !schema.is_null() && !catalog::admits_path(schema) {
                if binds(&node, Some(schema), reach, &mut Vec::new()) {
                    return Err(format!("Property '{prop}' of component '{name}' does not support dynamic data bindings (paths)."));
                }
                if let Value::Array(options) = &mut value
                    && catalog::takes_options(schema)
                {
                    for option in options.iter_mut().filter(|o| o.is_string()) {
                        *option = json!({ "label": option, "value": option });
                    }
                }
            }
            if let Some(words) = catalog::words(schema)
                && !value.is_object()
                && !value.is_array()
                && !value.as_str().is_some_and(|v| words.contains(&v))
            {
                let shown = value.as_str().map_or_else(|| value.to_string(), str::to_string);
                let allowed = words.iter().map(|w| format!("'{w}'")).collect::<Vec<_>>().join(", ");
                return Err(format!("Value '{shown}' is not a valid enum choice for property '{prop}' of component '{name}'. Allowed values are: [{allowed}]"));
            }
            if let Ok(Node::Path(path)) = self.followed(&node, reach) {
                bound.insert(prop.clone(), path.clone());
            }
            out.insert(prop, value);
        }
        if let Some(missing) = kind.required.iter().find(|r| !seen.contains(*r)) {
            return Err(format!("Component '{name}' is missing required property '{missing}'."));
        }
        if !checks.is_empty() {
            if !kind.checked {
                return Err(format!("Component '{name}' does not accept checks."));
            }
            self.bound = bound;
            let mut rules = Vec::new();
            for check in &checks {
                if let Node::Check { name, args } = check {
                    let (condition, message) = self.check(name, args, reach, false)?;
                    rules.push(json!({ "condition": condition, "message": message }));
                }
            }
            self.bound.clear();
            if !rules.is_empty() {
                out.insert("checks".into(), json!(rules));
            }
        }
        out.retain(|_, v| !v.is_null());
        Ok(Some(Value::Object(out)))
    }

    /// `?name(args, message)`: the call it stands for and what to say when it fails. The first argument is the path the
    /// component's property of the same name is bound to, unless it is given.
    fn check(&mut self, name: &str, args: &[Node], reach: &Reach, action: bool) -> Result<(Value, String)> {
        let mut rest: Vec<&Node> = Vec::new();
        let mut catalog_id: Option<Node> = None;
        for arg in args {
            let Node::Map(options) = arg else {
                rest.push(arg);
                continue;
            };
            let Some(id) = options.get("catalogId") else {
                rest.push(arg);
                continue;
            };
            let others: Vec<&str> = options.keys().map(String::as_str).filter(|k| *k != "catalogId").collect();
            if !others.is_empty() {
                return Err(format!("Unsupported key(s) in check options for '?{name}': {}. Only 'catalogId' is allowed.", others.join(", ")));
            }
            if catalog_id.as_ref().is_some_and(|had| had != id) {
                return Err(format!("Check '?{name}' specifies conflicting catalogId values."));
            }
            catalog_id = Some(id.clone());
        }
        let function = &resolve(false, name, catalog_id.as_ref())?.functions[name];
        let mut capital = name.chars();
        let mut message = format!("{}{} check failed", capital.next().into_iter().flat_map(char::to_uppercase).collect::<String>(), capital.as_str());
        let mut given = Vec::new();
        if let Some(path) = function.params.keys().next().and_then(|first| self.bound.get(first))
            && !matches!(rest.first(), Some(Node::Path(_)))
        {
            given.push(Node::Path(path.clone()));
        }
        let implied = given.len();
        for (i, arg) in rest.into_iter().enumerate() {
            match (function.params.get_index(i + implied), arg) {
                (Some((_, schema)), Node::Text(said)) if matches!(schema["type"].as_str(), Some("integer" | "number" | "boolean")) => {
                    message.clone_from(said);
                    break;
                }
                (Some(_), arg) => given.push(arg.clone()),
                (None, Node::Text(said)) => message.clone_from(said),
                (None, _) => {}
            }
        }
        let named = catalog_id.map(|id| ("catalogId".to_string(), id)).into_iter().collect();
        Ok((self.function(&Call { name: name.to_string(), args: given, named }, reach, action)?, message))
    }

    fn function(&mut self, call: &Call, reach: &Reach, action: bool) -> Result<Value> {
        let name = call.name.as_str();
        let mut named = call.named.clone();
        let catalog_id = named.shift_remove("catalogId");
        let from = resolve(false, name, catalog_id.as_ref())?;
        let params = &from.functions[name].params;
        let slot = Slot { action, ..Slot::default() };
        let mut args = Map::new();
        for (arg, param) in call.args.iter().zip(params.keys()) {
            if *arg != Node::Skipped {
                let value = self.value(arg, reach, &slot)?;
                if !value.is_null() {
                    args.insert(param.clone(), value);
                }
            }
        }
        for (key, arg) in &named {
            if !params.contains_key(key) {
                return Err(format!("Argument '{key}' is not a valid parameter of function '{name}'."));
            }
            if args.contains_key(key) {
                return Err(format!("Argument '{key}' of function '{name}' was provided multiple times."));
            }
            if *arg != Node::Skipped {
                let value = self.value(arg, reach, &slot)?;
                if !value.is_null() {
                    args.insert(key.clone(), value);
                }
            }
        }
        Ok(json!({ "@call": name, "catalogId": from.id, "args": args }))
    }

    fn event(&mut self, call: &Call, reach: &Reach) -> Result<Value> {
        if call.args.len() > 2 {
            return Err(format!("Event accepts at most 2 positional arguments (name, context), got {}.", call.args.len()));
        }
        if let Some(key) = call.named.keys().find(|k| !["userMessage", "context"].contains(&k.as_str())) {
            return Err(format!("Argument '{key}' is not a valid parameter of function 'Event'."));
        }
        if call.args.len() == 2 && call.named.contains_key("context") {
            return Err("Argument 'context' of function 'Event' was provided multiple times.".to_string());
        }
        let slot = Slot::default();
        let mut event = Map::new();
        event.insert("name".into(), call.args.first().map_or_else(|| Ok(json!("")), |name| self.value(name, reach, &slot))?);
        if let Some(node) = call.named.get("userMessage") {
            let said = self.value(node, reach, &slot)?;
            if !said.is_string() && said.get("@path").is_none() && said.get("@call").is_none() {
                return Err(format!("Event userMessage must be a string, a $path data binding or a function call, got {}.", described(node)));
            }
            event.insert("userMessage".into(), said);
        }
        if let Some(node) = call.args.get(1).or_else(|| call.named.get("context")) {
            let context = match self.value(node, reach, &slot)? {
                Value::Object(map) => map,
                Value::Array(items) => items.into_iter().filter_map(|i| if let Value::Object(map) = i { Some(map) } else { None }).flatten().collect(),
                _ => Map::new(),
            };
            event.insert("context".into(), Value::Object(context));
        }
        Ok(json!({ "event": event }))
    }

    fn value(&mut self, node: &Node, reach: &Reach, slot: &Slot) -> Result<Value> {
        Ok(match node {
            Node::Null => Value::Null,
            Node::Bool(on) => json!(on),
            Node::Number(n) => number(*n),
            Node::Text(text) => json!(text),
            Node::Path(path) => json!({ "@path": path }),
            Node::Skipped => return Err("'_' can only stand in for an argument.".to_string()),
            Node::Check { name, args } => self.check(name, args, reach, slot.action)?.0,
            Node::List(nodes) => {
                let schema = slot.schema.as_ref().and_then(catalog::items);
                let holds = schema.as_ref().map_or(Holds::Data, catalog::holds);
                let mut out = Vec::new();
                for (i, node) in nodes.iter().enumerate() {
                    let inner = Slot {
                        schema: schema.clone(),
                        action: slot.action || holds == Holds::Action,
                        child: slot.children || holds == Holds::Child,
                        children: holds == Holds::Children && matches!(node, Node::List(_)),
                        inline: slot.inline.clone().map(|(id, prop, _)| (id, prop, Some(i))),
                    };
                    out.push(self.value(node, reach, &inner)?);
                }
                Value::Array(out)
            }
            Node::Map(entries) => {
                let mut out = Map::new();
                for (key, node) in entries {
                    let schema = slot.schema.as_ref().and_then(|s| catalog::property(s, key));
                    let holds = schema.as_ref().map_or(Holds::Data, catalog::holds);
                    let inner = Slot {
                        schema,
                        action: slot.action || holds == Holds::Action,
                        child: holds == Holds::Child,
                        children: holds == Holds::Children && matches!(node, Node::List(_)),
                        inline: None,
                    };
                    out.insert(key.clone(), self.value(node, reach, &inner)?);
                }
                Value::Object(out)
            }
            Node::Variable(name) => {
                if let Some(id) = reach.ids.get(name) {
                    return Ok(json!(id));
                }
                match reach.symbols.get(name) {
                    Some(node) => {
                        if !self.resolving.insert(name.clone()) {
                            return Err(format!("Variable '{name}' refers to itself through its own value."));
                        }
                        let value = self.value(node, reach, &Slot { inline: None, ..slot.clone() });
                        self.resolving.remove(name);
                        value?
                    }
                    None if slot.child => json!(name),
                    None => return Err(format!("Variable '{name}' is not assigned in surface.")),
                }
            }
            Node::Call(call) => match call.name.as_str() {
                "_template" => self.template(call, reach, slot)?,
                "Event" => self.event(call, reach)?,
                _ if defines(call) => self.inline(call, reach, slot)?,
                _ => {
                    let called = self.function(call, reach, false)?;
                    if slot.action { json!({ "functionCall": called }) } else { called }
                }
            },
        })
    }

    /// `_template($/items, row)`: a component for each item of a list in the data.
    fn template(&mut self, call: &Call, reach: &Reach, slot: &Slot) -> Result<Value> {
        let [path, component, ..] = call.args.as_slice() else {
            return Err("_template helper requires exactly 2 arguments: path and templateComponent.".to_string());
        };
        let bound = self.value(path, reach, &Slot { action: slot.action, ..Slot::default() })?;
        let Some(bound) = bound.get("@path").cloned() else {
            return Err(format!("The first argument to _template must be a dynamic data binding path (prefixed by $), got: {}", described(path)));
        };
        let id = self.value(component, reach, &Slot { action: slot.action, child: true, ..Slot::default() })?;
        Ok(json!({ "path": bound, "componentId": id }))
    }

    /// A component written where its id goes: its id is made from the place.
    fn inline(&mut self, call: &Call, reach: &Reach, slot: &Slot) -> Result<Value> {
        self.inlines += 1;
        let id = match &slot.inline {
            Some((id, prop, Some(i))) => format!("{id}_{prop}_{i}"),
            Some((id, prop, None)) => format!("{id}_{prop}"),
            None => format!("_inline_{}", self.inlines),
        };
        let actual = match call.named.get("id") {
            Some(Node::Text(given)) if !given.is_empty() => given.clone(),
            _ => id.clone(),
        };
        if reach.symbols.contains_key(&actual) || reach.ids.values().any(|v| *v == actual) || !self.generated.insert(actual.clone()) {
            return Err(collision(&actual));
        }
        let before = self.extra.len();
        // Its checks look at its own bindings, and the component around it goes on with its own after.
        let around = std::mem::take(&mut self.bound);
        let made = self.component(&id, call, reach)?;
        self.bound = around;
        let Some(made) = made else { return Ok(json!(id)) };
        let id = made["id"].clone();
        self.extra.insert(before, made);
        Ok(id)
    }
}

fn collision(id: &str) -> String {
    format!("Generated inline component ID '{id}' collides with an existing component or variable ID.")
}

fn strip(path: &str) -> &str {
    path.strip_prefix("$/").or_else(|| path.strip_prefix('$')).unwrap_or(path)
}

/// Whether a call's name is that of a component (in the catalog it names, if it names one).
fn defines(call: &Call) -> bool {
    match call.named.get("catalogId") {
        Some(Node::Text(id)) if let Some(named) = catalog::find(id) => named.components.contains_key(&call.name),
        _ => catalog::of_component(&call.name).is_some(),
    }
}

fn function_of(name: &str, catalog_id: Option<&Node>) -> bool {
    match catalog_id {
        None => catalog::of_function(name).is_some(),
        Some(Node::Text(id)) => catalog::find(id).is_some_and(|c| c.functions.contains_key(name)),
        Some(_) => false,
    }
}

/// The catalog a component or a function is from.
fn resolve(component: bool, name: &str, catalog_id: Option<&Node>) -> Result<&'static Catalog> {
    let label = if component { "Component" } else { "Function" };
    let has = |c: &Catalog| if component { c.components.contains_key(name) } else { c.functions.contains_key(name) };
    let quoted = |found: Vec<&Catalog>| found.iter().map(|c| format!("'{}'", c.id)).collect::<Vec<_>>().join(", ");
    let defining: Vec<&'static Catalog> = catalog::catalogs().iter().filter(|c| has(c)).collect();
    let undefined = || format!("{label} '{name}' is not defined in the catalog.");
    let id = match catalog_id {
        None => return defining.first().copied().ok_or_else(undefined),
        Some(Node::Text(id)) if !id.is_empty() => id,
        Some(_) => return Err(format!("catalogId on {} '{name}' must be a non-empty string.", label.to_lowercase())),
    };
    let Some(named) = catalog::find(id) else {
        return Err(format!("{label} '{name}' targets unknown catalog '{id}'. Active catalogs: {}.", quoted(catalog::catalogs().iter().collect())));
    };
    if has(named) {
        return Ok(named);
    }
    if defining.is_empty() {
        return Err(undefined());
    }
    Err(format!("{label} '{name}' is not in catalog '{id}'. It is defined in: {}.", quoted(defining)))
}

fn id_of(component: &str, node: Option<&Node>) -> Result<Option<String>> {
    match node {
        None => Ok(None),
        Some(Node::Text(id)) if !id.is_empty() => {
            if catalog::is_name(id) {
                return Ok(Some(id.clone()));
            }
            Err(format!("Component id '{id}' on '{component}' is not a valid UAX 31 identifier."))
        }
        Some(_) => Err(format!("id on component '{component}' must be a non-empty string.")),
    }
}

/// The ids of the components that have names.
fn component_ids(symbols: &Symbols) -> Result<IndexMap<String, String>> {
    let mut ids: IndexMap<String, String> = IndexMap::new();
    for (name, node) in symbols {
        let Node::Call(call) = node else { continue };
        let given = id_of(&call.name, call.named.get("id"))?;
        if defines(call) {
            let id = given.unwrap_or_else(|| name.clone());
            if ids.values().any(|had| *had == id) {
                return Err(collision(&id));
            }
            ids.insert(name.clone(), id);
        }
    }
    Ok(ids)
}

/// Refuses values that would be too deep or too many with what their variables stand for in their place: a few lines can
/// say either.
fn measured<'a>(nodes: impl Iterator<Item = &'a Node>, reach: &Reach<'a>) -> Result<()> {
    /// How deep a value is, and how many there are in it.
    type Size = (usize, usize);
    struct Sizes<'a, 'r> {
        reach: &'r Reach<'a>,
        known: HashMap<&'a str, Size>,
        within: HashSet<&'a str>,
    }
    impl<'a> Sizes<'a, '_> {
        fn of(&mut self, node: &'a Node, around: usize) -> Result<Size> {
            let too_deep = || Err(format!("Values are nested more than {DEEPEST} deep."));
            if around >= DEEPEST {
                return too_deep();
            }
            let (deep, many) = match node {
                Node::Variable(name) => self.variable(name, around)?,
                Node::List(items) | Node::Check { args: items, .. } => self.all(items.iter(), around + 1)?,
                Node::Map(entries) => self.all(entries.values(), around + 1)?,
                Node::Call(call) => self.all(call.args.iter().chain(call.named.values()), around + 1)?,
                _ => (0, 0),
            };
            if around + deep >= DEEPEST {
                return too_deep();
            }
            Ok((deep + 1, many + 1))
        }

        /// Of values that stand in the same one, with `around` of them around each.
        fn all(&mut self, nodes: impl Iterator<Item = &'a Node>, around: usize) -> Result<Size> {
            let mut size: Size = (0, 0);
            for node in nodes {
                let (deep, many) = self.of(node, around)?;
                size = (size.0.max(deep), size.1.saturating_add(many));
            }
            if size.1 >= MOST {
                return Err(format!("There are more than {MOST} values, with each variable's value where it is used."));
            }
            Ok(size)
        }

        fn variable(&mut self, name: &'a str, around: usize) -> Result<Size> {
            if self.reach.ids.contains_key(name) {
                return Ok((0, 0));
            }
            if let Some(size) = self.known.get(name) {
                return Ok(*size);
            }
            let Some(node) = self.reach.symbols.get(name) else { return Ok((0, 0)) };
            if !self.within.insert(name) {
                return Err(format!("Variable '{name}' refers to itself through its own value."));
            }
            let size = self.of(node, around + 1)?;
            self.within.remove(name);
            self.known.insert(name, size);
            Ok(size)
        }
    }
    let mut sizes = Sizes { reach, known: HashMap::new(), within: HashSet::new() };
    sizes.all(nodes, 0).map(|_| ())
}

/// Whether an argument is a check, or a list of nothing else: `checks` takes them.
fn take_checks(node: &Node, checks: &mut Vec<Node>) -> bool {
    fn is_check(node: &Node) -> bool {
        match node {
            Node::Check { .. } => true,
            Node::List(items) => !items.is_empty() && items.iter().all(is_check),
            _ => false,
        }
    }
    if !is_check(node) {
        return false;
    }
    match node {
        Node::List(items) => checks.extend(items.iter().cloned()),
        other => checks.push(other.clone()),
    }
    true
}

/// The arguments without names, each with the property it is for. A last number skips optional words, which it can't be.
fn placed(name: &str, id: &str, kind: &Kind, args: &[&Node], named: &IndexMap<String, Node>, out: &mut Vec<(String, Node)>) -> Result<()> {
    let props: Vec<(&String, &Value)> = kind.props.iter().filter(|(k, _)| !kind.checked || *k != "checks").collect();
    let required = |prop: &str| kind.required.iter().any(|r| r == prop);
    let mut at = 0;
    for (i, arg) in args.iter().enumerate() {
        let Some((prop, schema)) = props.get(at) else {
            let list = props.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
            return Err(format!("{name} takes at most {} positional arguments ({list}), but component '{id}' passes {}.", props.len(), args.len()));
        };
        if matches!(arg, Node::Number(_)) && !catalog::accepts_number(schema) {
            let mut moved = false;
            if i == args.len() - 1 {
                let later: Vec<usize> = (at + 1..props.len()).filter(|j| !named.contains_key(props[*j].0) && catalog::accepts_number(props[*j].1)).collect();
                if let [target] = later[..]
                    && props[at..target].iter().all(|(prop, schema)| !required(prop) && catalog::words(schema).is_some_and(|w| !w.is_empty()))
                {
                    at = target;
                    moved = true;
                }
            }
            if !moved && !required(prop) {
                return Err(format!("Positional argument {} for component '{name}' is a number, which is not valid for optional property '{prop}'.", i + 1));
            }
        }
        out.push((props[at].0.clone(), (*arg).clone()));
        at += 1;
    }
    Ok(())
}

/// Whether a path stands somewhere in a value where the schema takes none.
fn binds<'a>(node: &'a Node, schema: Option<&Value>, reach: &Reach<'a>, seen: &mut Vec<&'a str>) -> bool {
    match node {
        Node::Path(_) => schema.is_some_and(|s| !catalog::admits_path(s)),
        Node::Variable(name) => {
            if seen.contains(&name.as_str()) {
                return false;
            }
            seen.push(name);
            let found = reach.symbols.get(name).is_some_and(|node| binds(node, schema, reach, seen));
            seen.pop();
            found
        }
        Node::List(items) => {
            let schema = schema.and_then(catalog::items);
            items.iter().any(|item| binds(item, schema.as_ref(), reach, seen))
        }
        Node::Map(entries) => entries.iter().any(|(k, v)| binds(v, schema.and_then(|s| catalog::property(s, k)).as_ref(), reach, seen)),
        _ => false,
    }
}

fn described(node: &Node) -> String {
    match node {
        Node::Call(call) => format!("a call to {}(...)", call.name),
        Node::Check { name, .. } => format!("a check (?{name})"),
        Node::Variable(name) => format!("the variable {name}"),
        Node::Path(path) => format!("the data binding ${path}"),
        Node::Map(_) => "a map literal".to_string(),
        Node::Skipped => "'_'".to_string(),
        Node::List(_) => "a list".to_string(),
        Node::Null => "null".to_string(),
        Node::Number(n) => format!("the number {}", number(*n)),
        Node::Bool(on) => format!("the boolean {on}"),
        Node::Text(text) => format!("the string {}", json!(text)),
    }
}

/// The place `key` names in a list or a map, made when it isn't there.
fn step<'v>(at: &'v mut Value, key: &str, path: &str) -> Result<&'v mut Value> {
    let Value::Array(items) = at else {
        return at.as_object_mut().map(|map| map.entry(key).or_insert(Value::Null)).ok_or_else(|| format!("Cannot set path '{path}'."));
    };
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

/// How many segments a path may have where something is put: each makes a list or a map in another.
pub const LONGEST_PATH: usize = 100;

pub fn too_long(path: &str) -> String {
    let start: String = path.chars().take(40).collect();
    format!("Cannot set path '{start}…': it has more than {LONGEST_PATH} segments.")
}

/// A segment of a path as a place in a list.
pub fn index_of(key: &str) -> Option<usize> {
    let digits = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()) && (key == "0" || !key.starts_with('0'));
    digits.then(|| key.parse().unwrap_or(usize::MAX))
}

/// Puts a value in the data a surface starts with.
fn set_path(data: &mut Value, path: &str, value: Value) -> Result<()> {
    let clean = strip(path);
    if clean.is_empty() {
        if !value.is_object() {
            return Err(format!("Cannot set root data model '{path}' to a non-map value."));
        }
        *data = value;
        return Ok(());
    }
    let keys: Vec<&str> = clean.split('/').collect();
    if keys.len() > LONGEST_PATH {
        return Err(too_long(path));
    }
    let mut at = data;
    for pair in keys.windows(2) {
        at = step(at, pair[0], path)?;
        match at {
            Value::Null => *at = if index_of(pair[1]).is_some() { json!([]) } else { json!({}) },
            Value::Array(_) | Value::Object(_) => {}
            _ => return Err(format!("Cannot set path '{path}': segment '{}' is a primitive value.", pair[0])),
        }
    }
    *step(at, keys[keys.len() - 1], path)? = value;
    Ok(())
}
