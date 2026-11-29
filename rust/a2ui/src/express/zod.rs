//! Validating a value against a recorded Zod schema ([`super::facts::ZodNode`]) as Zod 3 does, and writing its issues
//! as `@a2ui/web_core`'s `formatZodIssue` does: the order of the issues, which branch of a union is kept, when an
//! object's unknown keys are reported, and the words.

use serde_json::{Map, Value as Json};

use super::facts::{FACTS, ZodNode};

/// A Zod issue, with what `formatZodIssue` reads.
#[derive(Debug, Clone)]
pub enum Issue {
    InvalidType {
        path: Vec<String>,
        expected: String,
        received: String,
    },
    Union {
        path: Vec<String>,
        errors: Vec<Vec<Issue>>,
    },
    UnrecognizedKeys {
        path: Vec<String>,
        keys: Vec<String>,
    },
    InvalidEnum {
        path: Vec<String>,
        options: Vec<String>,
        received: String,
    },
    Custom {
        path: Vec<String>,
        message: String,
    },
    Other {
        path: Vec<String>,
        message: String,
    },
}

impl Issue {
    fn path(&self) -> &[String] {
        match self {
            Issue::InvalidType { path, .. }
            | Issue::Union { path, .. }
            | Issue::UnrecognizedKeys { path, .. }
            | Issue::InvalidEnum { path, .. }
            | Issue::Custom { path, .. }
            | Issue::Other { path, .. } => path,
        }
    }

    /// `formatZodIssue`.
    pub fn format(&self) -> String {
        let path = if self.path().is_empty() {
            "root".to_string()
        } else {
            self.path().join(".")
        };
        match self {
            Issue::Union { errors, .. } => {
                let flat: Vec<String> = errors.iter().flatten().map(Issue::format).collect();
                if flat.is_empty() {
                    format!("{path}: Invalid union")
                } else {
                    flat.join("; ")
                }
            }
            Issue::UnrecognizedKeys { keys, .. } => format!(
                "{path}: Unrecognized key(s) in object: {}",
                keys.iter()
                    .map(|k| format!("'{k}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Issue::InvalidEnum {
                options, received, ..
            } => format!(
                "{path}: Invalid enum value. Expected {}, received '{received}'",
                options.join(" | ")
            ),
            Issue::InvalidType {
                expected, received, ..
            } => format!("{path}: Expected {expected}, received {received}"),
            Issue::Custom { message, .. } | Issue::Other { message, .. } => {
                format!("{path}: {message}")
            }
        }
    }
}

/// The issues of a failed parse, joined as `PayloadValidator` joins them.
pub fn format_issues(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(Issue::format)
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Valid,
    Dirty,
    Aborted,
}

/// Zod's `getParsedType`.
fn parsed_type(v: Option<&Json>) -> &'static str {
    match v {
        None => "undefined",
        Some(Json::Null) => "null",
        Some(Json::Bool(_)) => "boolean",
        Some(Json::Number(_)) => "number",
        Some(Json::String(_)) => "string",
        Some(Json::Array(_)) => "array",
        Some(Json::Object(_)) => "object",
    }
}

struct Parser<'a> {
    nodes: &'a [ZodNode],
}

type Out = (Status, Option<Json>);

fn with(path: &[String], key: &str) -> Vec<String> {
    let mut p = path.to_vec();
    p.push(key.to_string());
    p
}

impl Parser<'_> {
    fn parse(&self, id: usize, v: Option<&Json>, path: &[String], issues: &mut Vec<Issue>) -> Out {
        let invalid = |issues: &mut Vec<Issue>, expected: &str| {
            issues.push(Issue::InvalidType {
                path: path.to_vec(),
                expected: expected.to_string(),
                received: parsed_type(v).to_string(),
            });
            (Status::Aborted, None)
        };
        match &self.nodes[id] {
            ZodNode::String => match v {
                Some(Json::String(_)) => (Status::Valid, v.cloned()),
                _ => invalid(issues, "string"),
            },
            ZodNode::Number { int } => match v {
                Some(Json::Number(n)) => {
                    if *int && n.as_f64().is_some_and(|f| f.fract() != 0.0) {
                        issues.push(Issue::InvalidType {
                            path: path.to_vec(),
                            expected: "integer".into(),
                            received: "float".into(),
                        });
                        return (Status::Dirty, v.cloned());
                    }
                    (Status::Valid, v.cloned())
                }
                _ => invalid(issues, "number"),
            },
            ZodNode::Boolean => match v {
                Some(Json::Bool(_)) => (Status::Valid, v.cloned()),
                _ => invalid(issues, "boolean"),
            },
            ZodNode::Null => match v {
                Some(Json::Null) => (Status::Valid, v.cloned()),
                _ => invalid(issues, "null"),
            },
            ZodNode::Any | ZodNode::Unknown => (Status::Valid, v.cloned()),
            ZodNode::Never => invalid(issues, "never"),
            ZodNode::Enum { values } => match v {
                Some(Json::String(s)) if values.contains(s) => (Status::Valid, v.cloned()),
                Some(Json::String(s)) => {
                    issues.push(Issue::InvalidEnum {
                        path: path.to_vec(),
                        options: values.clone(),
                        received: s.clone(),
                    });
                    (Status::Aborted, None)
                }
                _ => invalid(
                    issues,
                    &values
                        .iter()
                        .map(|o| format!("'{o}'"))
                        .collect::<Vec<_>>()
                        .join(" | "),
                ),
            },
            ZodNode::Literal { value } => {
                if v == Some(value) {
                    (Status::Valid, v.cloned())
                } else {
                    issues.push(Issue::Other {
                        path: path.to_vec(),
                        message: format!("Invalid literal value, expected {value}"),
                    });
                    (Status::Aborted, None)
                }
            }
            ZodNode::Optional { inner } => match v {
                None => (Status::Valid, None),
                _ => self.parse(*inner, v, path, issues),
            },
            ZodNode::Nullable { inner } => match v {
                Some(Json::Null) => (Status::Valid, v.cloned()),
                _ => self.parse(*inner, v, path, issues),
            },
            ZodNode::Default { inner, value } => match v {
                None => self.parse(*inner, Some(value), path, issues),
                _ => self.parse(*inner, v, path, issues),
            },
            ZodNode::Lazy { inner } => self.parse(*inner, v, path, issues),
            ZodNode::Array { item, min, max } => {
                let Some(Json::Array(items)) = v else {
                    return invalid(issues, "array");
                };
                let mut status = Status::Valid;
                if let Some(min) = min
                    && items.len() < *min
                {
                    issues.push(Issue::Other {
                        path: path.to_vec(),
                        message: format!("Array must contain at least {min} element(s)"),
                    });
                    status = Status::Dirty;
                }
                if let Some(max) = max
                    && items.len() > *max
                {
                    issues.push(Issue::Other {
                        path: path.to_vec(),
                        message: format!("Array must contain at most {max} element(s)"),
                    });
                    status = Status::Dirty;
                }
                let mut out = Vec::new();
                let mut aborted = false;
                for (i, x) in items.iter().enumerate() {
                    let (s, val) = self.parse(*item, Some(x), &with(path, &i.to_string()), issues);
                    match s {
                        Status::Aborted => aborted = true,
                        Status::Dirty => status = Status::Dirty,
                        Status::Valid => {}
                    }
                    out.push(val.unwrap_or(Json::Null));
                }
                if aborted {
                    (Status::Aborted, None)
                } else {
                    (status, Some(Json::Array(out)))
                }
            }
            ZodNode::Record { value } => {
                let Some(Json::Object(map)) = v else {
                    return invalid(issues, "object");
                };
                let mut status = Status::Valid;
                let mut aborted = false;
                let mut out = Map::new();
                for (k, x) in map {
                    let (s, val) = self.parse(*value, Some(x), &with(path, k), issues);
                    match s {
                        Status::Aborted => aborted = true,
                        Status::Dirty => status = Status::Dirty,
                        Status::Valid => {}
                    }
                    if let Some(val) = val {
                        out.insert(k.clone(), val);
                    }
                }
                if aborted {
                    (Status::Aborted, None)
                } else {
                    (status, Some(Json::Object(out)))
                }
            }
            ZodNode::Object {
                shape,
                unknown_keys,
                catchall,
            } => {
                let Some(Json::Object(map)) = v else {
                    return invalid(issues, "object");
                };
                let mut status = Status::Valid;
                let mut aborted = false;
                let mut out = Map::new();
                for (k, node) in shape {
                    let (s, val) = self.parse(*node, map.get(k), &with(path, k), issues);
                    match s {
                        Status::Aborted => aborted = true,
                        Status::Dirty => status = Status::Dirty,
                        Status::Valid => {}
                    }
                    if let Some(val) = val
                        && (map.contains_key(k) || !val.is_null())
                    {
                        out.insert(k.clone(), val);
                    }
                }
                let extra: Vec<&String> = map
                    .keys()
                    .filter(|k| !shape.iter().any(|(s, _)| s == *k))
                    .collect();
                if let Some(c) = catchall {
                    for k in extra {
                        let (s, val) = self.parse(*c, map.get(k), &with(path, k), issues);
                        match s {
                            Status::Aborted => aborted = true,
                            Status::Dirty => status = Status::Dirty,
                            Status::Valid => {}
                        }
                        if let Some(val) = val {
                            out.insert(k.clone(), val);
                        }
                    }
                } else if unknown_keys == "passthrough" {
                    for k in extra {
                        out.insert(k.clone(), map[k].clone());
                    }
                } else if unknown_keys == "strict" && !extra.is_empty() {
                    issues.push(Issue::UnrecognizedKeys {
                        path: path.to_vec(),
                        keys: extra.into_iter().cloned().collect(),
                    });
                    status = Status::Dirty;
                }
                if aborted {
                    (Status::Aborted, None)
                } else {
                    (status, Some(Json::Object(out)))
                }
            }
            ZodNode::Union { options } => {
                let mut dirty: Option<(Out, Vec<Issue>)> = None;
                let mut errors = Vec::new();
                for o in options {
                    let mut own = Vec::new();
                    let r = self.parse(*o, v, path, &mut own);
                    match r.0 {
                        Status::Valid => return r,
                        Status::Dirty if dirty.is_none() => dirty = Some((r, own)),
                        _ => errors.push(own),
                    }
                }
                if let Some((r, own)) = dirty {
                    issues.extend(own);
                    return r;
                }
                issues.push(Issue::Union {
                    path: path.to_vec(),
                    errors,
                });
                (Status::Aborted, None)
            }
            ZodNode::Intersection { left, right } => {
                let l = self.parse(*left, v, path, issues);
                let r = self.parse(*right, v, path, issues);
                if l.0 == Status::Aborted || r.0 == Status::Aborted {
                    return (Status::Aborted, None);
                }
                let merged = merge(l.1.as_ref(), r.1.as_ref());
                let Some(merged) = merged else {
                    issues.push(Issue::Other {
                        path: path.to_vec(),
                        message: "Intersection results could not be merged".into(),
                    });
                    return (Status::Aborted, None);
                };
                let status = if l.0 == Status::Dirty || r.0 == Status::Dirty {
                    Status::Dirty
                } else {
                    Status::Valid
                };
                (status, merged)
            }
            ZodNode::Refine {
                inner,
                kind,
                message,
            } => {
                let (s, val) = self.parse(*inner, v, path, issues);
                if s == Status::Aborted {
                    return (s, None);
                }
                let ok = match kind.as_str() {
                    "defined" => val.is_some(),
                    "path" => val
                        .as_ref()
                        .and_then(Json::as_object)
                        .is_some_and(|o| o.get("@path").is_some() || o.get("path").is_some()),
                    "call" => val
                        .as_ref()
                        .and_then(Json::as_object)
                        .is_some_and(|o| o.get("@call").is_some() || o.get("call").is_some()),
                    _ => val.as_ref().and_then(Json::as_object).is_none_or(|o| {
                        !["@path", "path", "@call", "call"]
                            .iter()
                            .any(|k| o.contains_key(*k))
                    }),
                };
                if ok {
                    (s, val)
                } else {
                    issues.push(Issue::Custom {
                        path: path.to_vec(),
                        message: message.clone(),
                    });
                    (Status::Dirty, val)
                }
            }
        }
    }
}

/// Zod's `mergeValues` of an intersection's two results: `None` when they don't merge (`Some(None)` is undefined).
fn merge(a: Option<&Json>, b: Option<&Json>) -> Option<Option<Json>> {
    match (a, b) {
        (None, None) => Some(None),
        (Some(Json::Object(x)), Some(Json::Object(y))) => {
            let mut out = x.clone();
            for (k, v) in y {
                if let Some(existing) = x.get(k) {
                    out.insert(k.clone(), merge(Some(existing), Some(v))??);
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            Some(Some(Json::Object(out)))
        }
        (Some(Json::Array(x)), Some(Json::Array(y))) => {
            if x.len() != y.len() {
                return None;
            }
            let items: Option<Vec<Json>> = x
                .iter()
                .zip(y)
                .map(|(p, q)| merge(Some(p), Some(q)).flatten())
                .collect();
            Some(items.map(Json::Array))
        }
        (Some(x), Some(y)) if x == y => Some(Some(x.clone())),
        _ => None,
    }
}

/// Parses `value` against the recorded schema node `id`: the issues, if it failed.
pub fn safe_parse(id: usize, value: Option<&Json>) -> Result<(), Vec<Issue>> {
    let mut issues = Vec::new();
    let (status, _) = Parser {
        nodes: &FACTS.nodes,
    }
    .parse(id, value, &[], &mut issues);
    if status == Status::Valid && issues.is_empty() {
        Ok(())
    } else {
        Err(issues)
    }
}
