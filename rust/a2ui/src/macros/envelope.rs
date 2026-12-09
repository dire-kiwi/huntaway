//! The component envelope fields (packages/a2ui/src/macros/envelope.ts, ported from A2UI's Python agent SDK at
//! 5ff1b05f: utils/component_envelope.py, and `_instance_envelope_value` and `_apply_envelope_fields` of
//! transformers/macros/expander.py). The envelope fields (`catalogId`, `metadata`, `accessibility`, `checks`) carry an
//! `@` from v1.0 (`@catalogId`…); readers of v1.0 also take the bare keys of earlier payloads, unless the component
//! declares a property of that name. Apache-2.0, as the code it ports.

use serde_json::Value as Json;

use crate::builder::flatten::WireComponent;

/// The bare names of the component envelope fields.
pub const ENVELOPE_MIXIN_NAMES: [&str; 4] = ["catalogId", "metadata", "accessibility", "checks"];

/// Names a component (or a macro) declares as properties of its own rather than as envelope fields.
pub type Custom<'a> = &'a dyn Fn(&str) -> bool;

/// No such names.
pub fn none(_: &str) -> bool {
    false
}

/// The key a writer uses for an envelope field: `@<name>` from v1.0.
pub fn envelope_key(name: &str, at_least_v10: bool) -> String {
    if at_least_v10 {
        format!("@{name}")
    } else {
        name.to_string()
    }
}

/// The key that holds an envelope field on `component`, or `None` when neither is present.
pub fn envelope_read_key(
    component: &WireComponent,
    name: &str,
    at_least_v10: bool,
    custom: Custom,
) -> Option<String> {
    if at_least_v10 {
        let at = format!("@{name}");
        if component.contains_key(&at) {
            return Some(at);
        }
        if custom(name) {
            return None;
        }
    }
    component.contains_key(name).then(|| name.to_string())
}

/// The value of an envelope field on `component` (`None` when it sets none; null as it is written).
pub fn get_envelope_value<'a>(
    component: &'a WireComponent,
    name: &str,
    at_least_v10: bool,
    custom: Custom,
) -> Option<&'a Json> {
    envelope_read_key(component, name, at_least_v10, custom).and_then(|k| component.get(&k))
}

/// Whether a component key holds an envelope field.
pub fn is_envelope_key(key: &str, at_least_v10: bool, custom: Custom) -> bool {
    if let Some(bare) = key.strip_prefix('@')
        && ENVELOPE_MIXIN_NAMES.contains(&bare)
    {
        return at_least_v10;
    }
    ENVELOPE_MIXIN_NAMES.contains(&key) && !custom(key)
}

/// How a v1.0 writer spells the envelope fields: `@catalogId`… (the spec from the `@` cutover), or bare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvelopeKeys {
    #[default]
    At,
    Bare,
}

/// `component` with its `@` envelope keys written bare (`@catalogId` → `catalogId`…), in place of where they were; a
/// key whose bare form is already there stays as it is. For renderers from before the `@` cutover, such as the
/// published `@a2ui/web_core` 0.15, which refuse the `@` keys.
pub fn with_bare_envelope_keys(component: &WireComponent) -> WireComponent {
    let mut out = WireComponent::new();
    for (key, value) in component {
        let bare = key
            .strip_prefix('@')
            .filter(|b| ENVELOPE_MIXIN_NAMES.contains(b));
        let k = match bare {
            Some(b) if !component.contains_key(b) => b.to_string(),
            _ => key.clone(),
        };
        out.insert(k, value.clone());
    }
    out
}

/// An envelope field of a macro instance. The `@` key wins from v1.0; the bare key is the legacy fallback unless the
/// macro declares a parameter of that name (then it is an argument). `None` when the instance sets none.
fn instance_envelope_value<'a>(
    comp: &'a WireComponent,
    name: &str,
    is_v10: bool,
    declared: Custom,
) -> Option<&'a Json> {
    let key = envelope_read_key(comp, name, is_v10, declared)?;
    if key == name && declared(name) {
        return None;
    }
    comp.get(&key).filter(|v| !v.is_null())
}

/// Moves the envelope fields of a macro instance onto its expanded root: `accessibility` and (from v1.0) `metadata`
/// merge with what the root has (`metadata.extensions` too), and `checks` are appended to the root's. The instance's
/// `catalogId` names the macro's catalog, so it is never copied.
pub fn apply_envelope_fields(
    comp: &WireComponent,
    declared: Custom,
    expanded: &mut [WireComponent],
    instance_id: Option<&str>,
    is_v10: bool,
    write_at_keys: bool,
) {
    let Some(mut root) = expanded.len().checked_sub(1) else {
        return;
    };
    if let Some(id) = instance_id
        && let Some(i) = expanded
            .iter()
            .rposition(|item| item.get("id").and_then(Json::as_str) == Some(id))
    {
        root = i;
    }
    let target = &mut expanded[root];
    let read = |name: &str| instance_envelope_value(comp, name, is_v10, declared).cloned();

    if let Some(copy) = read("accessibility") {
        let key = envelope_key("accessibility", write_at_keys);
        let merged = match (target.get(&key), &copy) {
            (Some(Json::Object(existing)), Json::Object(c)) => {
                let mut m = existing.clone();
                c.iter().for_each(|(k, v)| {
                    m.insert(k.clone(), v.clone());
                });
                Json::Object(m)
            }
            _ => copy,
        };
        target.insert(key, merged);
    }

    if let Some(copy) = read("checks") {
        let key = envelope_key("checks", write_at_keys);
        let merged = match (target.get(&key), &copy) {
            (Some(Json::Array(existing)), Json::Array(c)) => {
                Json::Array(existing.iter().chain(c.iter()).cloned().collect())
            }
            _ => copy,
        };
        target.insert(key, merged);
    }

    if !is_v10 {
        return;
    }
    if let Some(copy) = read("metadata") {
        let key = envelope_key("metadata", write_at_keys);
        let merged = match (target.get(&key), &copy) {
            (Some(Json::Object(existing)), Json::Object(c)) => {
                let mut m = existing.clone();
                c.iter().for_each(|(k, v)| {
                    m.insert(k.clone(), v.clone());
                });
                if let (Some(Json::Object(a)), Some(Json::Object(b))) =
                    (existing.get("extensions"), c.get("extensions"))
                {
                    let mut ext = a.clone();
                    b.iter().for_each(|(k, v)| {
                        ext.insert(k.clone(), v.clone());
                    });
                    m.insert("extensions".into(), Json::Object(ext));
                }
                Json::Object(m)
            }
            _ => copy,
        };
        target.insert(key, merged);
    }
}
