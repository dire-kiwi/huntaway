//! The Express compiler (`@a2ui/agent` 0.1, inference-formats/express/compiler.js, `ExpressCompiler.compile` for a
//! final block): statements into surface scopes, each scope's components, data and surface messages. Its errors are
//! worded as the TypeScript's, as `check()` shows them (without the help line).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as Json, json};

use super::facts::{FACTS, Helper, Slot};
use super::syntax::{MAX_DEPTH, Node, Statement, SyntaxError, js_insert, parse, too_deep};
use crate::macros::definition::is_valid_uax31_identifier;

/// A compile error: the message `check()` shows.
pub type Error = String;
type R<T> = Result<T, Error>;

/// A JavaScript number as JSON writes it: an integer when it is one.
pub fn js_number(n: f64) -> Json {
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        Json::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Json::Null, Json::Number)
    }
}

/// JavaScript's `String(n)` of a number.
pub fn js_number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else if n.abs() >= 1e21 || (n != 0.0 && n.abs() < 1e-6) {
        let s = format!("{n:e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        format!("{m}e{}{}", if e < 0 { "-" } else { "+" }, e.abs())
    } else {
        format!("{n}")
    }
}

/// JavaScript's `${value}` of a compiled value.
fn js_text(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.as_f64().map_or_else(|| n.to_string(), js_number_text),
        Json::String(s) => s.clone(),
        Json::Array(items) => items
            .iter()
            .map(|i| {
                if i.is_null() {
                    String::new()
                } else {
                    js_text(i)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Json::Object(_) => "[object Object]".into(),
    }
}

/// The AST as JSON, as the TypeScript visitor's objects stringify.
pub fn node_json(node: &Node) -> Json {
    match node {
        Node::Null => Json::Null,
        Node::Bool(b) => Json::Bool(*b),
        Node::Number(n) => js_number(*n),
        Node::String(s) => Json::String(s.clone()),
        Node::Array(items) => Json::Array(items.iter().map(node_json).collect()),
        Node::Map(entries) => {
            json!({ "kind": "map", "entries": Json::Object(entries.iter().map(|(k, v)| (k.clone(), node_json(v))).collect()) })
        }
        Node::Path(p) => json!({ "kind": "path", "path": p }),
        Node::Check { name, args } => {
            json!({ "kind": "check", "name": name, "args": args.iter().map(node_json).collect::<Vec<_>>() })
        }
        Node::Call { name, args, kwargs } => json!({
            "kind": "call",
            "name": name,
            "args": args.iter().map(node_json).collect::<Vec<_>>(),
            "kwargs": Json::Object(kwargs.iter().map(|(k, v)| (k.clone(), node_json(v))).collect()),
        }),
        Node::Variable(n) => json!({ "kind": "variable", "name": n }),
        Node::Skipped => json!({ "kind": "skipped" }),
    }
}

/// The statements as JSON, as the TypeScript visitor gives them.
pub fn statements_json(statements: &[Statement]) -> Json {
    Json::Array(
        statements
            .iter()
            .map(|s| match s {
                Statement::Assign(t, v) => json!(["ASSIGN", t, node_json(v)]),
                Statement::Expr(v) => json!(["EXPR", node_json(v)]),
            })
            .collect(),
    )
}

fn kwarg<'a>(kwargs: &'a [(String, Node)], key: &str) -> Option<&'a Node> {
    kwargs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn describe(node: &Node) -> String {
    match node {
        Node::Call { name, .. } => format!("a call to {name}(...)"),
        Node::Check { name, .. } => format!("a check (?{name})"),
        Node::Variable(n) => format!("the variable {n}"),
        Node::Path(p) => format!("the data binding ${p}"),
        Node::Map(_) => "a map literal".into(),
        Node::Skipped => "'_'".into(),
        Node::Array(_) => "a list".into(),
        Node::Null => "null".into(),
        Node::Bool(b) => format!("the boolean {b}"),
        Node::Number(n) => format!("the number {}", js_number(*n)),
        Node::String(s) => format!("the string {}", Json::String(s.clone())),
    }
}

fn is_check_expression(node: &Node) -> bool {
    match node {
        Node::Check { .. } => true,
        Node::Array(items) => !items.is_empty() && items.iter().all(is_check_expression),
        _ => false,
    }
}

const EVENT_KEYWORDS: [&str; 2] = ["userMessage", "context"];

/// A surface scope: the statements after a `surface(…)` (or before any).
#[derive(Debug, Clone)]
struct Scope {
    surface_id: String,
    send_data_model: Option<bool>,
    update: bool,
    raw_extensions: Option<Node>,
    raw_symbols: Vec<(String, Node)>,
    data_paths: Vec<(String, Node)>,
}

impl Scope {
    fn new(surface_id: &str) -> Scope {
        Scope {
            surface_id: surface_id.to_string(),
            send_data_model: None,
            update: false,
            raw_extensions: None,
            raw_symbols: Vec::new(),
            data_paths: Vec::new(),
        }
    }

    fn symbol(&self, name: &str) -> Option<&Node> {
        self.raw_symbols
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }
}

enum Unit {
    Scope(Scope),
    Delete(String),
    Call(Node, Option<usize>),
}

#[derive(Default)]
struct Ctx {
    extra_components: Vec<Map<String, Json>>,
    generated_ids: HashSet<String>,
    inline_counter: usize,
    call_counter: usize,
    active_bound_paths: Vec<(String, Json)>,
    resolving: HashSet<String>,
    /// How many values the one being compiled is in.
    depth: usize,
}

#[derive(Clone, Copy)]
struct Inline<'a> {
    parent_id: &'a str,
    property: &'a str,
    index: Option<usize>,
}

/// The Express compiler over some of the recorded catalogs, in order.
pub struct Compiler {
    catalogs: Vec<String>,
    version: String,
}

fn validation(m: impl Into<String>) -> Error {
    m.into()
}

impl Compiler {
    /// A compiler for the catalogs of `ids` (each one recorded in the facts), in order.
    pub fn new(ids: &[&str]) -> Compiler {
        let version = ids
            .first()
            .and_then(|id| FACTS.catalog(id))
            .map_or("1.0".to_string(), |c| c.protocol_version.clone());
        Compiler {
            catalogs: ids.iter().map(|s| s.to_string()).collect(),
            version,
        }
    }

    fn helper(&self, id: &str) -> Option<&'static Helper> {
        FACTS.catalog(id).map(|c| &c.helper)
    }

    fn defining(&self, kind: Kind, name: &str) -> Vec<&str> {
        self.catalogs
            .iter()
            .filter(|id| {
                self.helper(id).is_some_and(|h| {
                    if kind == Kind::Component {
                        h.components.contains_key(name)
                    } else {
                        h.functions.contains_key(name)
                    }
                })
            })
            .map(String::as_str)
            .collect()
    }

    fn defines_component(&self, name: &str, explicit: Option<&Node>) -> bool {
        if let Some(Node::String(cid)) = explicit
            && let Some(h) = self
                .catalogs
                .iter()
                .find(|c| *c == cid)
                .and_then(|c| self.helper(c))
        {
            return h.components.contains_key(name);
        }
        !self.defining(Kind::Component, name).is_empty()
    }

    fn defines_function(&self, name: &str, explicit: Option<&Node>) -> bool {
        match explicit {
            Some(Node::String(cid)) => {
                self.catalogs.iter().any(|c| c == cid)
                    && self
                        .helper(cid)
                        .is_some_and(|h| h.functions.contains_key(name))
            }
            Some(_) => false,
            None => !self.defining(Kind::Function, name).is_empty(),
        }
    }

    fn active(&self) -> String {
        self.catalogs
            .iter()
            .map(|c| format!("'{c}'"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn unknown_symbol(&self, kind: Kind, name: &str, cid: Option<&str>) -> Error {
        let defining = self.defining(kind, name);
        if defining.is_empty() {
            return match kind {
                Kind::Component => format!("Component '{name}' is not defined in the catalog."),
                Kind::Function => format!("Function '{name}' is not defined in the catalog."),
            };
        }
        format!(
            "{} '{name}' is not in catalog '{}'. It is defined in: {}.",
            kind.label(),
            cid.unwrap_or(""),
            defining
                .iter()
                .map(|c| format!("'{c}'"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    /// `resolveSymbol`: the helper of the catalog that defines `name`, and the catalog id to write (when several
    /// catalogs are active).
    fn resolve_symbol(
        &self,
        kind: Kind,
        name: &str,
        explicit: Option<&Node>,
    ) -> R<(&'static Helper, Option<String>)> {
        if let Some(explicit) = explicit {
            let Node::String(cid) = explicit else {
                return Err(validation(format!(
                    "catalogId on {} '{name}' must be a non-empty string.",
                    kind.word()
                )));
            };
            if cid.is_empty() {
                return Err(validation(format!(
                    "catalogId on {} '{name}' must be a non-empty string.",
                    kind.word()
                )));
            }
            let Some(helper) = self
                .catalogs
                .iter()
                .any(|c| c == cid)
                .then(|| self.helper(cid))
                .flatten()
            else {
                return Err(format!(
                    "{} '{name}' targets unknown catalog '{cid}'. Active catalogs: {}.",
                    kind.label(),
                    self.active()
                ));
            };
            let defined = if kind == Kind::Component {
                helper.components.contains_key(name)
            } else {
                helper.functions.contains_key(name)
            };
            if !defined {
                return Err(self.unknown_symbol(kind, name, Some(cid)));
            }
            return Ok((helper, Some(cid.clone())));
        }
        let matches = self.defining(kind, name);
        if matches.len() > 1 {
            let ids = matches
                .iter()
                .map(|c| format!("'{c}'"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "{} '{name}' is defined in several catalogs: {ids}. Name the catalog to use with a catalogId argument.",
                kind.label()
            ));
        }
        let Some(cid) = matches.first() else {
            return Err(self.unknown_symbol(kind, name, None));
        };
        let helper = self
            .helper(cid)
            .ok_or_else(|| self.unknown_symbol(kind, name, None))?;
        Ok((helper, (self.catalogs.len() > 1).then(|| cid.to_string())))
    }

    fn surface_catalog_id(&self) -> Option<&str> {
        (self.catalogs.len() == 1).then(|| self.catalogs[0].as_str())
    }

    /// Compiles a final block's Express into its messages, its surfaces `surface_id` unless it names one.
    pub fn compile(&self, source: &str, surface_id: &str) -> R<Vec<Json>> {
        let statements = parse(&strip_sentinel_tags(source)).map_err(syntax_message)?;
        let units = self.build_units(statements, surface_id)?;
        if units.is_empty() {
            return Err(undefined_root());
        }
        let mut ctx = Ctx::default();
        let mut out = Vec::new();
        let empty = Scope::new("");
        for unit in &units {
            match unit {
                Unit::Delete(id) => out
                    .push(json!({ "version": self.version, "deleteSurface": { "surfaceId": id } })),
                Unit::Call(stmt, at) => {
                    // A standalone call reads its scope's symbols as the block leaves them.
                    let scope = match at.map(|i| &units[i]) {
                        Some(Unit::Scope(s)) => s,
                        _ => &empty,
                    };
                    out.push(self.compile_standalone_call(stmt, scope, &mut ctx)?);
                }
                Unit::Scope(scope) => out.extend(self.compile_scope(scope, &mut ctx)?),
            }
        }
        Ok(out)
    }

    fn build_units(&self, statements: Vec<Statement>, surface_id: &str) -> R<Vec<Unit>> {
        let mut units: Vec<Unit> = Vec::new();
        let mut current: Option<usize> = None;
        for stmt in statements {
            match stmt {
                Statement::Expr(Node::Call { name, args, kwargs }) => {
                    if name == "surface" {
                        let scope = self.parse_surface_call(&args, &kwargs)?;
                        units.push(Unit::Scope(scope));
                        current = Some(units.len() - 1);
                    } else if name == "deleteSurface" {
                        units.push(Unit::Delete(parse_delete_surface_id(&args, &kwargs)?));
                    } else {
                        units.push(Unit::Call(Node::Call { name, args, kwargs }, current));
                    }
                }
                Statement::Expr(_) => {}
                Statement::Assign(var, value) => {
                    let idx = match current {
                        Some(i) => i,
                        None => {
                            units.push(Unit::Scope(Scope::new(surface_id)));
                            units.len() - 1
                        }
                    };
                    current = Some(idx);
                    if let Unit::Scope(scope) = &mut units[idx] {
                        if var.starts_with('$') {
                            scope.data_paths.retain(|(k, _)| *k != var);
                            scope.data_paths.push((var, value));
                        } else {
                            js_insert(&mut scope.raw_symbols, var, value);
                        }
                    }
                }
            }
        }
        Ok(units)
    }

    fn parse_surface_call(&self, args: &[Node], kwargs: &[(String, Node)]) -> R<Scope> {
        if args.is_empty() {
            return Err(validation(
                "surface() requires at least 1 argument: surface(\"surface_id\").",
            ));
        }
        if args.len() > 2 {
            return Err(validation(
                "surface() takes at most 2 positional arguments: surface(id) or surface(id, catalogId).",
            ));
        }
        let Node::String(surface_id) = &args[0] else {
            return Err(validation(
                "The first argument to surface() must be a string literal.",
            ));
        };
        let mut catalog_id = String::new();
        if args.len() == 2 {
            if kwarg(kwargs, "catalogId").is_some() {
                return Err(validation(
                    "Duplicate catalogId in surface(): specified both positionally and as a keyword argument.",
                ));
            }
            let Node::String(c) = &args[1] else {
                return Err(validation(
                    "The second argument to surface() must be a catalog ID string.",
                ));
            };
            catalog_id = c.clone();
        }
        let mut scope = Scope::new(surface_id);
        for (k, val) in kwargs {
            match k.as_str() {
                "catalogId" => {
                    let Node::String(c) = val else {
                        return Err(validation(
                            "The catalogId argument to surface() must be a string.",
                        ));
                    };
                    catalog_id = c.clone();
                }
                "sendDataModel" => {
                    let Node::Bool(b) = val else {
                        return Err(validation(
                            "The sendDataModel argument to surface() must be a boolean.",
                        ));
                    };
                    scope.send_data_model = Some(*b);
                }
                "update" => {
                    let Node::Bool(b) = val else {
                        return Err(validation(
                            "The update argument to surface() must be a boolean.",
                        ));
                    };
                    scope.update = *b;
                }
                "extensions" => scope.raw_extensions = Some(val.clone()),
                _ => {
                    return Err(validation(format!(
                        "Unknown keyword argument '{k}' in surface()."
                    )));
                }
            }
        }
        if scope.update && scope.raw_extensions.is_some() {
            return Err(validation(
                "surface() with update=true does not accept extensions.",
            ));
        }
        if !catalog_id.is_empty() {
            if self.catalogs.len() > 1 {
                return Err(format!(
                    "surface() names catalog '{catalog_id}', but a surface names no catalog when several catalogs are active. Component and function names resolve across the active catalogs, or take catalogId=\"...\" when shared."
                ));
            }
            if catalog_id != self.catalogs[0] {
                return Err(format!(
                    "Surface '{surface_id}' targets unknown catalog '{catalog_id}'. Active catalogs: {}.",
                    self.active()
                ));
            }
        }
        Ok(scope)
    }

    fn compile_standalone_call(&self, stmt: &Node, scope: &Scope, ctx: &mut Ctx) -> R<Json> {
        ctx.call_counter += 1;
        let (compiled, call_id) =
            self.compile_function_call(stmt, scope, &HashMap::new(), ctx, false, true)?;
        let mut call_function = Map::new();
        call_function.insert(
            "catalogId".into(),
            compiled
                .get("catalogId")
                .cloned()
                .unwrap_or_else(|| Json::String(self.catalogs[0].clone())),
        );
        for (k, v) in compiled {
            call_function.insert(k, v);
        }
        Ok(json!({
            "version": self.version,
            "callRendererFunction": { "functionCallId": call_id.unwrap_or_else(|| format!("call_{}", ctx.call_counter)), "callFunction": call_function },
        }))
    }

    fn collect_component_ids(&self, scope: &Scope) -> R<HashMap<String, String>> {
        let mut ids = HashMap::new();
        let mut seen = HashSet::new();
        for (var, ast) in &scope.raw_symbols {
            let Node::Call { name, kwargs, .. } = ast else {
                continue;
            };
            let explicit = kwarg(kwargs, "id");
            if let Some(e) = explicit {
                check_explicit_id(e, name)?;
            }
            if self.defines_component(name, kwarg(kwargs, "catalogId")) {
                let resolved = match explicit {
                    Some(Node::String(s)) => s.clone(),
                    _ => var.clone(),
                };
                if !seen.insert(resolved.clone()) {
                    return Err(id_collision(&resolved));
                }
                ids.insert(var.clone(), resolved);
            }
        }
        Ok(ids)
    }

    fn compile_scope(&self, scope: &Scope, ctx: &mut Ctx) -> R<Vec<Json>> {
        ctx.generated_ids.clear();
        let comp_ids = self.collect_component_ids(scope)?;
        let mut components = Vec::new();
        for (var, ast) in &scope.raw_symbols {
            if let Some(c) = self.compile_ast_node(var, ast, scope, &comp_ids, ctx)? {
                components.push(c);
            }
        }
        components.append(&mut ctx.extra_components);
        let has_root = components
            .iter()
            .any(|c| c.get("id").and_then(Json::as_str) == Some("root"));
        if scope.update || !has_root {
            if scope.raw_extensions.is_some() {
                return Err(validation(
                    "surface() extensions require a surface-creating scope with a root component.",
                ));
            }
            return self.compile_update_scope(scope, components, &comp_ids, ctx);
        }
        let mut data_model = Json::Object(Map::new());
        for (path, ast) in &scope.data_paths {
            let value =
                self.compile_value(ast, scope, &comp_ids, ctx, false, None, false, false, None)?;
            set_nested_path(&mut data_model, path, value)?;
        }
        let metadata = match &scope.raw_extensions {
            Some(raw) => Some(
                json!({ "extensions": self.compile_extensions_map(raw, scope, &comp_ids, ctx, &format!("surface '{}'", scope.surface_id))? }),
            ),
            None => None,
        };
        let mut create = Map::new();
        create.insert("surfaceId".into(), Json::String(scope.surface_id.clone()));
        if let Some(cid) = self.surface_catalog_id() {
            create.insert("catalogId".into(), Json::String(cid.to_string()));
        }
        if let Some(s) = scope.send_data_model {
            create.insert("sendDataModel".into(), Json::Bool(s));
        }
        create.insert(
            "components".into(),
            Json::Array(components.into_iter().map(Json::Object).collect()),
        );
        if data_model.as_object().is_some_and(|m| !m.is_empty()) {
            create.insert("dataModel".into(), data_model);
        }
        if let Some(m) = metadata {
            create.insert("metadata".into(), m);
        }
        Ok(vec![
            json!({ "version": self.version, "createSurface": create }),
        ])
    }

    fn compile_update_scope(
        &self,
        scope: &Scope,
        components: Vec<Map<String, Json>>,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
    ) -> R<Vec<Json>> {
        let mut updates = Vec::new();
        for (path, ast) in &scope.data_paths {
            let pointer = format!("/{}", strip_path_prefix(path));
            let value =
                self.compile_value(ast, scope, comp_ids, ctx, false, None, false, false, None)?;
            if pointer == "/" && !value.is_object() {
                return Err(validation(
                    "Cannot assign a non-map value to the root data path '$/'.",
                ));
            }
            updates.push(json!({ "version": self.version, "updateDataModel": { "surfaceId": scope.surface_id, "path": pointer, "value": value } }));
        }
        if components.is_empty() {
            if !updates.is_empty() {
                return Ok(updates);
            }
            return Err(undefined_root());
        }
        let mut out = vec![
            json!({ "version": self.version, "updateComponents": { "surfaceId": scope.surface_id, "components": components } }),
        ];
        out.extend(updates);
        Ok(out)
    }

    fn resolve_ast_var<'a>(
        &self,
        node: &'a Node,
        scope: &'a Scope,
        seen: &mut HashSet<String>,
    ) -> R<&'a Node> {
        let mut cur = node;
        while let Node::Variable(name) = cur {
            if seen.contains(name) {
                return Err(validation(format!(
                    "Variable '{name}' refers to itself through its own value."
                )));
            }
            let Some(next) = scope.symbol(name) else {
                return Err(validation(format!("Undefined variable '{name}'.")));
            };
            seen.insert(name.clone());
            cur = next;
        }
        Ok(cur)
    }

    fn check_extensions_ast(
        &self,
        node: &Node,
        scope: &Scope,
        subject: &str,
        depth: usize,
    ) -> R<()> {
        // Also where a variable that holds itself (`a = {x: a}`) ends.
        if depth > MAX_DEPTH {
            return Err(validation(format!(
                "extensions on {subject} are {}.",
                too_deep()
            )));
        }
        let resolved = self.resolve_ast_var(node, scope, &mut HashSet::new())?;
        match resolved {
            Node::Map(entries) => entries
                .iter()
                .try_for_each(|(_, v)| self.check_extensions_ast(v, scope, subject, depth + 1)),
            Node::Array(items) => items
                .iter()
                .try_for_each(|v| self.check_extensions_ast(v, scope, subject, depth + 1)),
            Node::Call { name, args, kwargs } => {
                let cat = kwarg(kwargs, "catalogId");
                if self.defines_component(name, cat) {
                    return Err(validation(format!(
                        "extensions on {subject} cannot contain component '{name}'."
                    )));
                }
                if cat.is_none()
                    && matches!(
                        name.as_str(),
                        "Event" | "_template" | "surface" | "deleteSurface"
                    )
                {
                    return Err(validation(format!(
                        "extensions on {subject} cannot contain '{name}()'."
                    )));
                }
                args.iter()
                    .try_for_each(|v| self.check_extensions_ast(v, scope, subject, depth + 1))?;
                kwargs
                    .iter()
                    .try_for_each(|(_, v)| self.check_extensions_ast(v, scope, subject, depth + 1))
            }
            _ => Ok(()),
        }
    }

    fn compile_extensions_map(
        &self,
        raw: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        subject: &str,
    ) -> R<Json> {
        let top = self.resolve_ast_var(raw, scope, &mut HashSet::new())?;
        if !matches!(top, Node::Map(_)) {
            return Err(validation(format!(
                "extensions on {subject} must be a map."
            )));
        }
        self.check_extensions_ast(top, scope, subject, 0)?;
        let compiled =
            self.compile_value(raw, scope, comp_ids, ctx, false, None, false, false, None)?;
        let Json::Object(record) = &compiled else {
            return Err(validation(format!(
                "extensions on {subject} must be a map."
            )));
        };
        for k in record.keys() {
            if !is_valid_uax31_identifier(k) {
                return Err(validation(format!(
                    "Extension key '{k}' on {subject} is not a valid UAX 31 identifier."
                )));
            }
        }
        Ok(compiled)
    }

    fn compile_ast_node(
        &self,
        var: &str,
        ast: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
    ) -> R<Option<Map<String, Json>>> {
        let Node::Call {
            name: comp_name,
            args,
            kwargs,
        } = ast
        else {
            return Ok(None);
        };
        let mut raw_kwargs: Vec<(String, Node)> = kwargs.clone();
        let explicit_catalog = take(&mut raw_kwargs, "catalogId");
        let explicit_id = take(&mut raw_kwargs, "id");
        if let Some(e) = &explicit_id {
            check_explicit_id(e, comp_name)?;
        }
        if !self.defines_component(comp_name, explicit_catalog.as_ref())
            && ((explicit_catalog.is_none()
                && matches!(
                    comp_name.as_str(),
                    "Event" | "_template" | "surface" | "deleteSurface"
                ))
                || self.defines_function(comp_name, explicit_catalog.as_ref()))
        {
            return Ok(None);
        }
        let (helper, resolved_catalog) =
            self.resolve_symbol(Kind::Component, comp_name, explicit_catalog.as_ref())?;
        let facts = &helper.components[comp_name.as_str()];
        let comp_id = match &explicit_id {
            Some(Node::String(s)) => s.clone(),
            _ => comp_ids
                .get(var)
                .cloned()
                .unwrap_or_else(|| var.to_string()),
        };
        let properties = &facts.properties;
        let has_extensions_prop = properties.iter().any(|p| p == "extensions");
        let raw_extensions = if has_extensions_prop {
            None
        } else {
            take(&mut raw_kwargs, "extensions")
        };
        let mut comp: Vec<(String, Json)> = vec![
            ("id".into(), Json::String(comp_id.clone())),
            ("component".into(), Json::String(comp_name.clone())),
        ];
        if let Some(cid) = resolved_catalog {
            comp.push(("catalogId".into(), Json::String(cid)));
        }
        if let Some(raw) = &raw_extensions {
            let ext = self.compile_extensions_map(
                raw,
                scope,
                comp_ids,
                ctx,
                &format!("component '{comp_name}'"),
            )?;
            comp.push(("metadata".into(), json!({ "extensions": ext })));
        }
        let check_prop = facts.check_rule.clone();
        let non_check: Vec<&String> = properties
            .iter()
            .filter(|p| Some(*p) != check_prop.as_ref())
            .collect();
        let mut raw_checks: Vec<Node> = Vec::new();
        let mut pos_args: Vec<&Node> = Vec::new();
        for arg in args {
            if is_check_expression(arg) {
                match arg {
                    Node::Array(items) => raw_checks.extend(items.iter().cloned()),
                    other => raw_checks.push(other.clone()),
                }
                continue;
            }
            pos_args.push(arg);
        }
        let required = &facts.required;
        let mut pairs: Vec<(String, Node)> = Vec::new();
        let mut prop_idx = 0;
        let accepts_number = |p: &str| {
            facts
                .slots
                .get(p)
                .and_then(|s| s.as_ref())
                .is_some_and(|s| s.accepts_number)
        };
        let has_enum = |p: &str| facts.enums.get(p).is_some_and(|e| !e.is_empty());
        for (arg_idx, arg) in pos_args.iter().enumerate() {
            if prop_idx >= non_check.len() {
                return Err(validation(format!(
                    "{comp_name} takes at most {} positional arguments ({}), but component '{comp_id}' passes {}.",
                    non_check.len(),
                    non_check
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    pos_args.len()
                )));
            }
            if matches!(arg, Node::Number(_)) && !accepts_number(non_check[prop_idx]) {
                let mut moved = false;
                if arg_idx == pos_args.len() - 1 {
                    let later: Vec<usize> = (prop_idx + 1..non_check.len())
                        .filter(|&i| {
                            kwarg(&raw_kwargs, non_check[i]).is_none()
                                && accepts_number(non_check[i])
                        })
                        .collect();
                    if let [target] = later.as_slice() {
                        let all_optional_enums = (prop_idx..*target)
                            .all(|i| !required.contains(non_check[i]) && has_enum(non_check[i]));
                        if all_optional_enums {
                            prop_idx = *target;
                            moved = true;
                        }
                    }
                }
                if !moved && !required.contains(non_check[prop_idx]) && helper.common_types_loaded {
                    return Err(validation(format!(
                        "Positional argument {} for component '{comp_name}' is a number, which is not valid for optional property '{}'.",
                        arg_idx + 1,
                        non_check[prop_idx]
                    )));
                }
            }
            pairs.push((non_check[prop_idx].clone(), (*arg).clone()));
            prop_idx += 1;
        }
        for (k, v) in &raw_kwargs {
            if is_check_expression(v) {
                match v {
                    Node::Array(items) => raw_checks.extend(items.iter().cloned()),
                    other => raw_checks.push(other.clone()),
                }
                continue;
            }
            pairs.push((k.clone(), v.clone()));
        }
        let mut seen_props: HashSet<String> = HashSet::new();
        let mut bound_paths: Vec<(String, Json)> = Vec::new();
        for (prop, arg) in &pairs {
            if !properties.contains(prop) {
                return Err(validation(format!(
                    "Property '{prop}' is not a valid property of component '{comp_name}'."
                )));
            }
            if !seen_props.insert(prop.clone()) {
                return Err(validation(format!(
                    "Property '{prop}' of component '{comp_name}' was provided multiple times."
                )));
            }
            if matches!(arg, Node::Skipped) {
                set_entry(&mut comp, prop.clone(), Json::Null);
                continue;
            }
            let slot = facts.slots.get(prop).and_then(|s| s.as_ref());
            let prop_type = slot.and_then(|s| s.ty.as_deref());
            let is_action = slot.is_some_and(|s| s.action);
            let inline = Inline {
                parent_id: &comp_id,
                property: prop,
                index: None,
            };
            let mut mapped = self.compile_value(
                arg,
                scope,
                comp_ids,
                ctx,
                is_action,
                Some(inline),
                prop_type == Some("Child"),
                prop_type == Some("ChildList") && matches!(arg, Node::Array(_)),
                slot,
            )?;
            if let Some(s) = slot
                && !s.admits_path
            {
                check_data_bindings(comp_name, prop, arg, Some(s), scope)?;
                if s.options
                    && let Json::Array(items) = &mut mapped
                {
                    for item in items.iter_mut() {
                        if let Json::String(opt) = item {
                            *item = json!({ "label": opt, "value": opt });
                        }
                    }
                }
            }
            if let Some(values) = facts.enums.get(prop)
                && !(mapped.is_object() || mapped.is_array())
                && !values.iter().any(|v| same_value(v, &mapped))
            {
                let list = format!(
                    "[{}]",
                    values
                        .iter()
                        .map(|e| format!("'{}'", js_text(e)))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                return Err(validation(format!(
                    "Value '{}' is not a valid enum choice for property '{prop}' of component '{comp_name}'. Allowed values are: {list}",
                    js_text(&mapped)
                )));
            }
            set_entry(&mut comp, prop.clone(), mapped.clone());
            if resolves_to_path(arg, scope) {
                bound_paths.push((prop.clone(), mapped));
            }
        }
        for req in required {
            if req == "id" || req == "component" {
                continue;
            }
            if !seen_props.contains(req) {
                return Err(validation(format!(
                    "Component '{comp_name}' is missing required property '{req}'."
                )));
            }
        }
        ctx.active_bound_paths = bound_paths;
        if !raw_checks.is_empty() {
            let Some(check_prop) = &check_prop else {
                return Err(validation(format!(
                    "Component '{comp_name}' does not accept checks."
                )));
            };
            let mut compiled = Vec::new();
            for rc in &raw_checks {
                if let Node::Check { name, args } = rc {
                    compiled
                        .push(self.compile_check_call(name, args, scope, comp_ids, ctx, false)?);
                }
            }
            if !compiled.is_empty() {
                set_entry(&mut comp, check_prop.clone(), Json::Array(compiled));
            }
        }
        ctx.active_bound_paths = Vec::new();
        Ok(Some(
            comp.into_iter().filter(|(_, v)| !v.is_null()).collect(),
        ))
    }

    fn compile_check_call(
        &self,
        check_name: &str,
        raw_args: &[Node],
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
    ) -> R<Json> {
        let mut remaining = Vec::new();
        let mut check_catalog: Option<Node> = None;
        for arg in raw_args {
            if let Node::Map(entries) = arg
                && let Some(cid) = kwarg(entries, "catalogId")
            {
                let others: Vec<&str> = entries
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .filter(|k| *k != "catalogId")
                    .collect();
                if !others.is_empty() {
                    return Err(validation(format!(
                        "Unsupported key(s) in check options for '?{check_name}': {}. Only 'catalogId' is allowed.",
                        others.join(", ")
                    )));
                }
                if check_catalog.as_ref().is_some_and(|c| c != cid) {
                    return Err(validation(format!(
                        "Check '?{check_name}' specifies conflicting catalogId values."
                    )));
                }
                check_catalog = Some(cid.clone());
                continue;
            }
            remaining.push(arg.clone());
        }
        let (helper, _) =
            self.resolve_symbol(Kind::Function, check_name, check_catalog.as_ref())?;
        let fn_facts = &helper.functions[check_name];
        let props = &fn_facts.properties;
        let mut first_upper = check_name.chars();
        let mut message = match first_upper.next() {
            Some(c) => format!("{}{} check failed", c.to_uppercase(), first_upper.as_str()),
            None => " check failed".to_string(),
        };
        let mut call_args: Vec<Node> = Vec::new();
        let mut injected = false;
        if let Some(first) = props.first() {
            let first_is_path = matches!(remaining.first(), Some(Node::Path(_)));
            if !first_is_path
                && let Some((_, bound)) = ctx.active_bound_paths.iter().find(|(k, _)| k == first)
                && !bound.is_null()
            {
                let raw = match bound.get(&helper.path) {
                    Some(Json::String(s)) => s.clone(),
                    Some(other) => js_text(other),
                    None => String::new(),
                };
                call_args.push(Node::Path(raw));
                injected = true;
            }
        }
        let start = usize::from(injected);
        for (c_idx, c_arg) in remaining.iter().enumerate() {
            let target = c_idx + start;
            if target < props.len() {
                let prop = &props[target];
                let is_message = matches!(c_arg, Node::String(_))
                    && fn_facts
                        .types
                        .get(prop)
                        .is_some_and(|t| matches!(t.as_str(), "integer" | "number" | "boolean"));
                if is_message {
                    if let Node::String(s) = c_arg {
                        message = s.clone();
                    }
                    break;
                }
                call_args.push(c_arg.clone());
            } else if let Node::String(s) = c_arg {
                message = s.clone();
            }
        }
        let mut inner_kwargs = Vec::new();
        if let Some(cid) = check_catalog {
            inner_kwargs.push(("catalogId".to_string(), cid));
        }
        let condition_call = Node::Call {
            name: check_name.to_string(),
            args: call_args,
            kwargs: inner_kwargs,
        };
        let (condition, _) =
            self.compile_function_call(&condition_call, scope, comp_ids, ctx, is_action, false)?;
        Ok(json!({ "condition": condition, "message": message }))
    }

    #[allow(clippy::type_complexity)]
    fn compile_function_call(
        &self,
        call: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
        allow_call_id: bool,
    ) -> R<(Map<String, Json>, Option<String>)> {
        let Node::Call { name, args, kwargs } = call else {
            return Ok((Map::new(), None));
        };
        let mut kwargs = kwargs.clone();
        let explicit_catalog = take(&mut kwargs, "catalogId");
        let mut call_id = None;
        if allow_call_id && let Some(raw) = take(&mut kwargs, "functionCallId") {
            match raw {
                Node::String(s) if !s.is_empty() => call_id = Some(s),
                _ => {
                    return Err(validation(format!(
                        "functionCallId on function '{name}' must be a non-empty string."
                    )));
                }
            }
        }
        let (helper, resolved_catalog) =
            self.resolve_symbol(Kind::Function, name, explicit_catalog.as_ref())?;
        let props = &helper.functions[name.as_str()].properties;
        let mut compiled: Vec<(String, Json)> = Vec::new();
        for (idx, arg) in args.iter().enumerate() {
            if idx < props.len() {
                if matches!(arg, Node::Skipped) {
                    continue;
                }
                let v = self.compile_value(
                    arg, scope, comp_ids, ctx, is_action, None, false, false, None,
                )?;
                if !v.is_null() {
                    js_insert(&mut compiled, props[idx].clone(), v);
                }
            }
        }
        for (k, v) in &kwargs {
            if !props.contains(k) {
                return Err(invalid_param(name, k, props));
            }
            if compiled.iter().any(|(c, _)| c == k) {
                return Err(duplicate_param(name, k));
            }
            if matches!(v, Node::Skipped) {
                continue;
            }
            let value =
                self.compile_value(v, scope, comp_ids, ctx, is_action, None, false, false, None)?;
            if !value.is_null() {
                js_insert(&mut compiled, k.clone(), value);
            }
        }
        let mut res = Map::new();
        res.insert(helper.call.clone(), Json::String(name.clone()));
        if let Some(cid) = resolved_catalog {
            res.insert("catalogId".into(), Json::String(cid));
        }
        res.insert("args".into(), Json::Object(compiled.into_iter().collect()));
        Ok((res, call_id))
    }

    fn compile_event_call(
        &self,
        args: &[Node],
        kwargs: &[(String, Node)],
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
    ) -> R<Json> {
        if args.len() > 2 {
            return Err(validation(format!(
                "Event accepts at most 2 positional arguments (name, context), got {}.",
                args.len()
            )));
        }
        for (k, _) in kwargs {
            if !EVENT_KEYWORDS.contains(&k.as_str()) {
                return Err(invalid_param("Event", k, &EVENT_KEYWORDS.map(String::from)));
            }
        }
        if args.len() == 2 && kwarg(kwargs, "context").is_some() {
            return Err(duplicate_param("Event", "context"));
        }
        let name = match args.first() {
            Some(a) => {
                self.compile_value(a, scope, comp_ids, ctx, false, None, false, false, None)?
            }
            None => Json::String(String::new()),
        };
        let mut event = Map::new();
        event.insert("name".into(), name);
        if let Some(um) = kwarg(kwargs, "userMessage") {
            let user_message =
                self.compile_value(um, scope, comp_ids, ctx, false, None, false, false, None)?;
            let binding_or_call = user_message
                .as_object()
                .is_some_and(|o| o.contains_key("@path") || o.contains_key("@call"));
            if !user_message.is_string() && !binding_or_call {
                return Err(validation(format!(
                    "Event userMessage must be a string, a $path data binding or a function call, got {}.",
                    describe(um)
                )));
            }
            event.insert("userMessage".into(), user_message);
        }
        let context = if args.len() == 2 {
            Some(&args[1])
        } else {
            kwarg(kwargs, "context")
        };
        let Some(context) = context else {
            return Ok(json!({ "event": event }));
        };
        let raw = self.compile_value(
            context, scope, comp_ids, ctx, false, None, false, false, None,
        )?;
        let mut merged: Vec<(String, Json)> = Vec::new();
        match raw {
            Json::Array(items) => {
                for item in items {
                    if let Json::Object(o) = item {
                        o.into_iter()
                            .for_each(|(k, v)| js_insert(&mut merged, k, v));
                    }
                }
            }
            Json::Object(o) => o
                .into_iter()
                .for_each(|(k, v)| js_insert(&mut merged, k, v)),
            _ => {}
        }
        event.insert("context".into(), Json::Object(merged.into_iter().collect()));
        Ok(json!({ "event": event }))
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_value(
        &self,
        val: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
        inline: Option<Inline>,
        allow_ref: bool,
        allow_list_refs: bool,
        slot: Option<&Slot>,
    ) -> R<Json> {
        if ctx.depth > MAX_DEPTH {
            return Err(validation(format!("The value is {}.", too_deep())));
        }
        // An error ends the compile, so the depth needn't be put back after one.
        ctx.depth += 1;
        let out = self.compile_value_within(
            val,
            scope,
            comp_ids,
            ctx,
            is_action,
            inline,
            allow_ref,
            allow_list_refs,
            slot,
        )?;
        ctx.depth -= 1;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_value_within(
        &self,
        val: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
        inline: Option<Inline>,
        allow_ref: bool,
        allow_list_refs: bool,
        slot: Option<&Slot>,
    ) -> R<Json> {
        match val {
            Node::Array(items) => {
                let item_slot = slot.and_then(Slot::item);
                let item_action = is_action || item_slot.is_some_and(|s| s.action);
                let item_type = item_slot.and_then(|s| s.ty.as_deref());
                let mut out = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    let inl = inline.map(|i| Inline {
                        index: Some(index),
                        ..i
                    });
                    out.push(self.compile_value(
                        item,
                        scope,
                        comp_ids,
                        ctx,
                        item_action,
                        inl,
                        allow_list_refs || item_type == Some("Child"),
                        item_type == Some("ChildList") && matches!(item, Node::Array(_)),
                        item_slot,
                    )?);
                }
                Ok(Json::Array(out))
            }
            Node::Map(entries) => {
                let mut out: Vec<(String, Json)> = Vec::new();
                for (k, v) in entries {
                    let entry_slot = slot.and_then(|s| s.prop(k));
                    let entry_action = is_action || entry_slot.is_some_and(|s| s.action);
                    let entry_type = entry_slot.and_then(|s| s.ty.as_deref());
                    let value = self.compile_value(
                        v,
                        scope,
                        comp_ids,
                        ctx,
                        entry_action,
                        None,
                        entry_type == Some("Child"),
                        entry_type == Some("ChildList") && matches!(v, Node::Array(_)),
                        entry_slot,
                    )?;
                    js_insert(&mut out, k.clone(), value);
                }
                Ok(Json::Object(out.into_iter().collect()))
            }
            Node::Path(p) => Ok(json!({ "@path": p })),
            Node::Variable(name) => self.compile_variable_ref(
                name,
                scope,
                comp_ids,
                ctx,
                is_action,
                allow_ref,
                allow_list_refs,
                slot,
            ),
            Node::Skipped => Err(validation("'_' can only stand in for an argument.")),
            Node::Check { name, args } => {
                let c = self.compile_check_call(name, args, scope, comp_ids, ctx, is_action)?;
                Ok(c["condition"].clone())
            }
            Node::Call { name, args, kwargs } => {
                if name == "_template" {
                    return self.compile_template(args, scope, comp_ids, ctx, is_action);
                }
                if name == "Event" {
                    return self.compile_event_call(args, kwargs, scope, comp_ids, ctx);
                }
                if self.defines_component(name, kwarg(kwargs, "catalogId")) {
                    return self.compile_inline_component(val, scope, comp_ids, ctx, inline);
                }
                let (compiled, _) =
                    self.compile_function_call(val, scope, comp_ids, ctx, false, false)?;
                if is_action {
                    return Ok(json!({ "functionCall": compiled }));
                }
                Ok(Json::Object(compiled))
            }
            Node::Null => Ok(Json::Null),
            Node::Bool(b) => Ok(Json::Bool(*b)),
            Node::Number(n) => Ok(js_number(*n)),
            Node::String(s) => Ok(Json::String(s.clone())),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_variable_ref(
        &self,
        name: &str,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
        allow_ref: bool,
        allow_list_refs: bool,
        slot: Option<&Slot>,
    ) -> R<Json> {
        if let Some(id) = comp_ids.get(name) {
            return Ok(Json::String(id.clone()));
        }
        if let Some(value) = scope.symbol(name) {
            if ctx.resolving.contains(name) {
                return Err(validation(format!(
                    "Variable '{name}' refers to itself through its own value."
                )));
            }
            ctx.resolving.insert(name.to_string());
            let out = self.compile_value(
                value,
                scope,
                comp_ids,
                ctx,
                is_action,
                None,
                allow_ref,
                allow_list_refs,
                slot,
            );
            ctx.resolving.remove(name);
            return out;
        }
        if !allow_ref {
            return Err(validation(format!(
                "Variable '{name}' is not assigned in surface."
            )));
        }
        Ok(Json::String(name.to_string()))
    }

    fn compile_template(
        &self,
        args: &[Node],
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        is_action: bool,
    ) -> R<Json> {
        if args.len() < 2 {
            return Err(
                "_template helper requires exactly 2 arguments: path and templateComponent.".into(),
            );
        }
        let path = self.compile_value(
            &args[0], scope, comp_ids, ctx, is_action, None, false, false, None,
        )?;
        let Some(p) = path.as_object().and_then(|o| o.get("@path")).cloned() else {
            let shown = match &args[0] {
                Node::String(s) => s.clone(),
                other => node_json(other).to_string(),
            };
            return Err(format!(
                "The first argument to _template must be a dynamic data binding path (prefixed by $), got: {shown}"
            ));
        };
        let comp = self.compile_value(
            &args[1], scope, comp_ids, ctx, is_action, None, true, false, None,
        )?;
        Ok(json!({ "path": p, "componentId": comp }))
    }

    fn compile_inline_component(
        &self,
        call: &Node,
        scope: &Scope,
        comp_ids: &HashMap<String, String>,
        ctx: &mut Ctx,
        inline: Option<Inline>,
    ) -> R<Json> {
        ctx.inline_counter += 1;
        let inline_id = match inline {
            Some(Inline {
                parent_id,
                property,
                index: Some(i),
            }) => format!("{parent_id}_{property}_{i}"),
            Some(Inline {
                parent_id,
                property,
                index: None,
            }) => format!("{parent_id}_{property}"),
            None => format!("_inline_{}", ctx.inline_counter),
        };
        let actual = match call {
            Node::Call { kwargs, .. } => match kwarg(kwargs, "id") {
                Some(Node::String(s)) if !s.is_empty() => s.clone(),
                _ => inline_id.clone(),
            },
            _ => inline_id.clone(),
        };
        if scope.symbol(&actual).is_some()
            || comp_ids.values().any(|v| *v == actual)
            || ctx.generated_ids.contains(&actual)
        {
            return Err(id_collision(&actual));
        }
        ctx.generated_ids.insert(actual);
        let start = ctx.extra_components.len();
        match self.compile_ast_node(&inline_id, call, scope, comp_ids, ctx)? {
            Some(compiled) => {
                let id = compiled.get("id").cloned().unwrap_or(Json::Null);
                ctx.extra_components.insert(start, compiled);
                Ok(id)
            }
            None => Ok(Json::String(inline_id)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Component,
    Function,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Component => "Component",
            Kind::Function => "Function",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Kind::Component => "component",
            Kind::Function => "function",
        }
    }
}

fn take(kwargs: &mut Vec<(String, Node)>, key: &str) -> Option<Node> {
    let i = kwargs.iter().position(|(k, _)| k == key)?;
    Some(kwargs.remove(i).1)
}

fn set_entry(entries: &mut Vec<(String, Json)>, key: String, value: Json) {
    match entries.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => entries.push((key, value)),
    }
}

/// `Array.prototype.includes` (SameValueZero) of an enum value and a compiled one.
fn same_value(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

fn check_explicit_id(explicit: &Node, comp_name: &str) -> R<()> {
    match explicit {
        Node::String(s) if !s.is_empty() => {
            if !is_valid_uax31_identifier(s) {
                return Err(validation(format!(
                    "Component id '{s}' on '{comp_name}' is not a valid UAX 31 identifier."
                )));
            }
            Ok(())
        }
        _ => Err(validation(format!(
            "id on component '{comp_name}' must be a non-empty string."
        ))),
    }
}

fn id_collision(id: &str) -> Error {
    format!(
        "Generated inline component ID '{id}' collides with an existing component or variable ID."
    )
}

fn undefined_root() -> Error {
    "Root target 'root' is not defined.".into()
}

fn invalid_param(fn_name: &str, param: &str, _valid: &[String]) -> Error {
    format!("Argument '{param}' is not a valid parameter of function '{fn_name}'.")
}

fn duplicate_param(fn_name: &str, param: &str) -> Error {
    format!("Argument '{param}' of function '{fn_name}' was provided multiple times.")
}

fn parse_delete_surface_id(args: &[Node], kwargs: &[(String, Node)]) -> R<String> {
    if let Some(Node::String(s)) = args.first() {
        return Ok(s.clone());
    }
    if let Some(Node::String(s)) = kwarg(kwargs, "surfaceId") {
        return Ok(s.clone());
    }
    Err(validation(
        "deleteSurface() requires the id of the surface to delete.",
    ))
}

fn resolves_to_path(node: &Node, scope: &Scope) -> bool {
    let mut seen = HashSet::new();
    let mut cur = node;
    while let Node::Variable(name) = cur {
        let Some(next) = scope.symbol(name) else {
            return false;
        };
        if !seen.insert(name.clone()) {
            return false;
        }
        cur = next;
    }
    matches!(cur, Node::Path(_))
}

fn check_data_bindings(
    comp_name: &str,
    prop: &str,
    val: &Node,
    slot: Option<&Slot>,
    scope: &Scope,
) -> R<()> {
    fn walk(
        comp_name: &str,
        prop: &str,
        v: &Node,
        s: Option<&Slot>,
        scope: &Scope,
        seen: &HashSet<String>,
    ) -> R<()> {
        match v {
            Node::Path(_) => {
                if s.is_some_and(|s| !s.admits_path) {
                    return Err(format!(
                        "Property '{prop}' of component '{comp_name}' does not support dynamic data bindings (paths)."
                    ));
                }
                Ok(())
            }
            Node::Variable(name) => {
                if !seen.contains(name)
                    && let Some(next) = scope.symbol(name)
                {
                    let mut seen = seen.clone();
                    seen.insert(name.clone());
                    return walk(comp_name, prop, next, s, scope, &seen);
                }
                Ok(())
            }
            Node::Array(items) => {
                let item = s.and_then(Slot::item);
                items
                    .iter()
                    .try_for_each(|i| walk(comp_name, prop, i, item, scope, seen))
            }
            Node::Map(entries) => entries.iter().try_for_each(|(k, sub)| {
                walk(comp_name, prop, sub, s.and_then(|s| s.prop(k)), scope, seen)
            }),
            _ => Ok(()),
        }
    }
    walk(comp_name, prop, val, slot, scope, &HashSet::new())
}

fn strip_path_prefix(path: &str) -> &str {
    path.strip_prefix("$/")
        .or_else(|| path.strip_prefix('$'))
        .unwrap_or(path)
}

fn is_index(segment: &str) -> bool {
    segment == "0"
        || (!segment.is_empty()
            && !segment.starts_with('0')
            && segment.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_index(segment: &str, path: &str) -> R<usize> {
    if !is_index(segment) {
        return Err(format!(
            "Cannot use non-numeric segment '{segment}' on an array in path '{path}'."
        ));
    }
    let idx: usize = segment.parse().unwrap_or(usize::MAX);
    if idx > 10000 {
        return Err(format!(
            "Cannot set path '{path}': array index '{segment}' exceeds maximum supported index (10000)."
        ));
    }
    Ok(idx)
}

/// `setNestedPath`: sets `$/a/b/0` in a data model, making the objects and arrays on the way.
fn set_nested_path(root: &mut Json, path: &str, value: Json) -> R<()> {
    let clean = strip_path_prefix(path);
    if clean.is_empty() {
        if !value.is_object() {
            return Err(format!(
                "Cannot set root data model '{path}' to a non-map value."
            ));
        }
        *root = value;
        return Ok(());
    }
    let keys: Vec<&str> = clean.split('/').collect();
    if keys.len() > MAX_DEPTH {
        return Err(format!("Cannot set a path {}.", too_deep()));
    }
    let mut current = root;
    for i in 0..keys.len() - 1 {
        let (segment, next) = (keys[i], keys[i + 1]);
        let make = || {
            if is_index(next) {
                Json::Array(Vec::new())
            } else {
                Json::Object(Map::new())
            }
        };
        current = match current {
            Json::Array(items) => {
                let idx = parse_index(segment, path)?;
                while items.len() <= idx {
                    items.push(Json::Null);
                }
                if items[idx].is_null() {
                    items[idx] = make();
                }
                if !(items[idx].is_object() || items[idx].is_array()) {
                    return Err(format!(
                        "Cannot set path '{path}': segment '{segment}' is a primitive value."
                    ));
                }
                &mut items[idx]
            }
            Json::Object(map) => {
                if map.get(segment).is_none_or(Json::is_null) {
                    obj_insert(map, segment, make());
                }
                let entry = map.get_mut(segment).expect("just set");
                if !(entry.is_object() || entry.is_array()) {
                    return Err(format!(
                        "Cannot set path '{path}': segment '{segment}' is a primitive value."
                    ));
                }
                entry
            }
            _ => {
                return Err(format!(
                    "Cannot set path '{path}': segment '{segment}' is a primitive value."
                ));
            }
        };
    }
    let last = keys[keys.len() - 1];
    match current {
        Json::Array(items) => {
            let idx = parse_index(last, path)?;
            while items.len() <= idx {
                items.push(Json::Null);
            }
            items[idx] = value;
        }
        Json::Object(map) => obj_insert(map, last, value),
        _ => {}
    }
    Ok(())
}

/// Sets a key in a JSON object as JavaScript orders an object's keys.
pub fn obj_insert(map: &mut Map<String, Json>, key: &str, value: Json) {
    let mut entries: Vec<(String, Json)> = std::mem::take(map).into_iter().collect();
    js_insert(&mut entries, key.to_string(), value);
    *map = entries.into_iter().collect();
}

/// The message of a syntax error, as `check()` shows it.
fn syntax_message(e: SyntaxError) -> Error {
    let inner = format!(
        "Syntax error at line {}:{}: {} (line {})",
        e.line, e.column, e.message, e.line
    );
    let located = format!(" - Line {}, Col {}", e.line, e.column);
    if e.lexer {
        format!("{inner}{located}")
    } else {
        format!("Failed to parse expression: {inner}{located}")
    }
}

// `stripSentinelTags`: `<a2ui>` and `</a2ui>` tags written inside the Express are dropped, with whatever is outside
// a pair of them; strings and comments are skipped over.

fn sentinel_at(s: &[char], pos: usize) -> Option<(bool, usize)> {
    if s.get(pos) != Some(&'<') {
        return None;
    }
    let lower = |i: usize| s.get(i).map(|c| c.to_ascii_lowercase());
    let tag = |i: usize, t: &str| t.chars().enumerate().all(|(k, c)| lower(i + k) == Some(c));
    if tag(pos + 1, "a2ui") {
        let after = pos + 5;
        if s.get(after) == Some(&'>') {
            return Some((true, after + 1));
        }
        if s.get(after).is_some_and(|c| c.is_whitespace()) {
            let mut i = after;
            while i < s.len() && s[i] != '>' {
                i += 1;
            }
            if i < s.len() {
                return Some((true, i + 1));
            }
        }
    }
    if tag(pos + 1, "/a2ui") {
        let mut i = pos + 6;
        while i < s.len() && s[i].is_whitespace() {
            i += 1;
        }
        if s.get(i) == Some(&'>') {
            return Some((false, i + 1));
        }
    }
    None
}

fn comment_end(s: &[char], pos: usize) -> Option<usize> {
    let n = s.len();
    let starts = |t: &str| {
        t.chars()
            .enumerate()
            .all(|(k, c)| s.get(pos + k) == Some(&c))
    };
    if starts("//") || s[pos] == '#' || starts("--") {
        let end = (pos..n).find(|&i| s[i] == '\n').unwrap_or(n);
        let mut j = pos + if s[pos] == '#' { 1 } else { 2 };
        while j < end {
            if s[j] == '<' && sentinel_at(s, j).is_some_and(|(open, _)| !open) {
                return Some(j);
            }
            j += 1;
        }
        return Some(end);
    }
    if starts("/*") {
        let mut i = pos + 2;
        while i + 1 < n {
            if s[i] == '*' && s[i + 1] == '/' {
                return Some(i + 2);
            }
            i += 1;
        }
        return Some(n);
    }
    None
}

fn string_end(s: &[char], pos: usize) -> Option<usize> {
    let n = s.len();
    let mut raw = false;
    let mut q = pos;
    if matches!(s[pos], 'r' | 'R')
        && pos + 1 < n
        && s[pos + 1] == '"'
        && (pos == 0 || !(s[pos - 1].is_ascii_alphanumeric() || s[pos - 1] == '_'))
    {
        raw = true;
        q = pos + 1;
    } else if s[pos] != '"' {
        return None;
    }
    let triple = s[q..].starts_with(&['"', '"', '"']);
    let mut i = q + if triple { 3 } else { 1 };
    while i < n {
        if !raw && s[i] == '\\' {
            i += 2;
            continue;
        }
        if triple && s[i..].starts_with(&['"', '"', '"']) {
            return Some(i + 3);
        }
        if !triple && s[i] == '"' {
            return Some(i + 1);
        }
        i += 1;
    }
    Some(n)
}

fn strip_sentinel_tags(text: &str) -> String {
    let s: Vec<char> = text.chars().collect();
    let n = s.len();
    let mut has_open = false;
    let mut i = 0;
    while i < n {
        if let Some(e) = string_end(&s, i) {
            i = e;
            continue;
        }
        if let Some(e) = comment_end(&s, i) {
            i = e;
            continue;
        }
        if sentinel_at(&s, i).is_some_and(|(open, _)| open) {
            has_open = true;
            break;
        }
        i += 1;
    }
    if !has_open && !(0..n).any(|i| sentinel_at(&s, i).is_some()) {
        return text.to_string();
    }
    let mut out = String::new();
    let mut inside = !has_open;
    let mut seg_start: Option<usize> = inside.then_some(0);
    let mut i = 0;
    while i < n {
        if let Some(e) = string_end(&s, i) {
            i = e;
            continue;
        }
        if let Some(e) = comment_end(&s, i) {
            i = e;
            continue;
        }
        if let Some((open, end)) = sentinel_at(&s, i) {
            if inside && let Some(st) = seg_start {
                out.extend(&s[st..i]);
            }
            inside = open;
            seg_start = open.then_some(end);
            i = end;
            continue;
        }
        i += 1;
    }
    if inside && let Some(st) = seg_start.filter(|&st| st < n) {
        out.extend(&s[st..]);
    }
    out
}
