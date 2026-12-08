//! What the adapter sets of a new (or resumed) ACP session (apps/server/src/agents/acp/session.ts), decided from the
//! session's answer: the model and the effort as select config options (or the older `session/set_model`), and the
//! board's permission mode as one of the agent's session modes; and the models a config offers (`acp-run
//! --list-models`).

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::sync::LazyLock;

use super::protocol::{ConfigOption, SessionResponse, config_options, select_values};
use crate::codex::spec::is_claude_model;
use crate::json::js_trim;

/// A setting to make: a select config option's value, or the older `session/set_model`/`session/set_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "_tag", rename_all_fields = "camelCase")]
pub enum Choice {
    Config {
        config_id: String,
        value: String,
    },
    SetModel {
        model_id: String,
    },
    SetMode {
        mode_id: String,
    },
    /// Asked for, but the agent doesn't offer it: a warning.
    Unavailable {
        what: String,
    },
    /// Nothing to do.
    None,
}

fn selects(session: &SessionResponse) -> Vec<ConfigOption> {
    config_options(session.config_options.as_deref())
        .into_iter()
        .filter(|o| o.kind.as_deref().is_none_or(|k| k == "select"))
        .collect()
}

fn offers(option: &ConfigOption, value: &str) -> bool {
    select_values(option).iter().any(|v| v.value == value)
}

/// The session's model config option: id `model`, else category `model`.
pub fn model_option(session: &SessionResponse) -> Option<ConfigOption> {
    let all = selects(session);
    all.iter()
        .find(|o| o.id == "model")
        .or_else(|| all.iter().find(|o| o.category.as_deref() == Some("model")))
        .cloned()
}

/// The session's effort config option (category `thought_level`).
pub fn effort_option(session: &SessionResponse) -> Option<ConfigOption> {
    selects(session)
        .into_iter()
        .find(|o| o.category.as_deref() == Some("thought_level"))
}

fn mode_option(session: &SessionResponse) -> Option<ConfigOption> {
    selects(session)
        .into_iter()
        .find(|o| o.category.as_deref() == Some("mode"))
}

fn current(option: Option<&ConfigOption>) -> Option<String> {
    match option?.current_value.as_ref()? {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

static CODEX_MODEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(gpt-|codex|o[0-9])").expect("a regex"));

/// A model name Codex's (`gpt-5.1`, `codex-mini`, `o3`).
fn is_codex_model(model: &str) -> bool {
    CODEX_MODEL.is_match(js_trim(model))
}

/// How to select model `wanted` (None: the agent's own): the agent's if it offers it, whatever its name. One it doesn't
/// offer is a warning, unless it is Claude's or Codex's: a pick left from a thread's earlier config.
pub fn model_choice(session: &SessionResponse, wanted: Option<&str>) -> Choice {
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else {
        return Choice::None;
    };
    let missing = if is_claude_model(wanted) || is_codex_model(wanted) {
        Choice::None
    } else {
        Choice::Unavailable {
            what: format!("the model {wanted}"),
        }
    };
    if let Some(option) = model_option(session) {
        if current(Some(&option)).as_deref() == Some(wanted) {
            return Choice::None;
        }
        return if offers(&option, wanted) {
            Choice::Config {
                config_id: option.id,
                value: wanted.into(),
            }
        } else {
            missing
        };
    }
    let legacy = session.models.as_ref();
    if legacy.and_then(|l| l.current_model_id.as_deref()) == Some(wanted) {
        return Choice::None;
    }
    if legacy
        .and_then(|l| l.available_models.as_ref())
        .is_some_and(|ms| ms.iter().any(|m| m.model_id == wanted))
    {
        return Choice::SetModel {
            model_id: wanted.into(),
        };
    }
    missing
}

/// How to select effort `wanted` (None: the agent's own); an agent without a `thought_level` option has none to set.
pub fn effort_choice(session: &SessionResponse, wanted: Option<&str>) -> Choice {
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else {
        return Choice::None;
    };
    let Some(option) = effort_option(session) else {
        return Choice::None;
    };
    if current(Some(&option)).as_deref() == Some(wanted) {
        return Choice::None;
    }
    if offers(&option, wanted) {
        Choice::Config {
            config_id: option.id,
            value: wanted.into(),
        }
    } else {
        Choice::Unavailable {
            what: format!("the effort {wanted}"),
        }
    }
}

/// The agent's mode ids for each of the board's permission modes, in order of preference. Every mode but "Bypass
/// permissions" ends with the agent's `default` (it asks), so a resumed session left in a mode that asks nothing is
/// always taken out of it.
pub fn mode_candidates(mode: &str) -> &'static [&'static str] {
    match mode {
        "bypassPermissions" => &["yolo", "bypassPermissions", "full-access", "full_access"],
        "auto" => &["auto", "default"],
        "acceptEdits" => &["auto_edit", "acceptEdits", "accept-edits", "default"],
        "plan" => &["plan", "default"],
        _ => &["default"],
    }
}

/// Whether the board's mode is one in which the agent asks nothing.
pub fn full_access(mode: &str) -> bool {
    mode == "bypassPermissions"
}

/// The agent's mode the session reports it's in (its mode config option's value, else the older `modes`'), if any.
pub fn current_mode(session: &SessionResponse) -> Option<String> {
    current(mode_option(session).as_ref()).or_else(|| {
        session
            .modes
            .as_ref()
            .and_then(|m| m.current_mode_id.clone())
    })
}

/// Whether the agent's mode `id` is one that asks nothing (one of "Bypass permissions"' candidates).
pub fn asks_nothing(id: Option<&str>) -> bool {
    id.is_some_and(|id| mode_candidates("bypassPermissions").contains(&id))
}

/// Whether the session reports any modes (a mode config option, or the older `modes` with some available).
pub fn reports_modes(session: &SessionResponse) -> bool {
    mode_option(session).is_some()
        || session
            .modes
            .as_ref()
            .and_then(|m| m.available_modes.as_ref())
            .is_some_and(|a| !a.is_empty())
}

/// The agent's mode for the board's `mode`: the first of its candidates the agent offers. An agent with modes but none
/// of the candidates is a warning; one with no modes has none to set.
pub fn mode_choice(session: &SessionResponse, mode: &str) -> Choice {
    let wanted = mode_candidates(mode);
    let unavailable = Choice::Unavailable {
        what: format!("a mode for the board's {mode}"),
    };
    if let Some(option) = mode_option(session) {
        let Some(id) = wanted.iter().find(|w| offers(&option, w)) else {
            return unavailable;
        };
        return if current(Some(&option)).as_deref() == Some(*id) {
            Choice::None
        } else {
            Choice::Config {
                config_id: option.id,
                value: (*id).into(),
            }
        };
    }
    let modes = session.modes.as_ref();
    let available = modes
        .and_then(|m| m.available_modes.as_deref())
        .unwrap_or_default();
    if available.is_empty() {
        return Choice::None;
    }
    let Some(id) = wanted
        .iter()
        .find(|w| available.iter().any(|m| m.id == **w))
    else {
        return unavailable;
    };
    if modes.and_then(|m| m.current_mode_id.as_deref()) == Some(*id) {
        Choice::None
    } else {
        Choice::SetMode {
            mode_id: (*id).into(),
        }
    }
}

/// The model the session is on: its model option's value, else the older `models`' current one.
pub fn current_model(session: &SessionResponse) -> Option<String> {
    current(model_option(session).as_ref()).or_else(|| {
        session
            .models
            .as_ref()
            .and_then(|m| m.current_model_id.clone())
    })
}

/// The session after its config options changed (`session/set_config_option` answers with all of them).
pub fn with_config_options(session: &SessionResponse, options: &Value) -> SessionResponse {
    match options {
        Value::Array(a) => SessionResponse {
            config_options: Some(a.clone()),
            ..session.clone()
        },
        _ => session.clone(),
    }
}

/// After `session/set_config_option` answered with nothing: config option `config_id` has `value`.
pub fn with_value(session: &SessionResponse, config_id: &str, value: &str) -> SessionResponse {
    let options = session
        .config_options
        .iter()
        .flatten()
        .map(|o| match o {
            Value::Object(m) if m.get("id").and_then(Value::as_str) == Some(config_id) => {
                let mut m = m.clone();
                m.insert("currentValue".into(), value.into());
                Value::Object(m)
            }
            other => other.clone(),
        })
        .collect();
    SessionResponse {
        config_options: Some(options),
        ..session.clone()
    }
}

/// After `session/set_model`, which answers with nothing.
pub fn with_model(session: &SessionResponse, model_id: &str) -> SessionResponse {
    let mut s = session.clone();
    if let Some(m) = s.models.as_mut() {
        m.current_model_id = Some(model_id.into());
    }
    s
}

/// One model of `acp-run --list-models`' line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ListedModel {
    pub id: String,
    pub name: String,
    #[serde(deserialize_with = "huntaway_protocol::json::required")]
    pub description: Option<String>,
}

/// `acp-run --list-models`' line: the models a config offers, the one it's on, and its efforts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ModelList {
    pub models: Vec<ListedModel>,
    #[serde(deserialize_with = "huntaway_protocol::json::required")]
    pub current: Option<String>,
    pub efforts: Vec<String>,
    #[serde(deserialize_with = "huntaway_protocol::json::required")]
    pub default_effort: Option<String>,
}

pub fn model_list(session: &SessionResponse) -> ModelList {
    let option = model_option(session);
    let models = match &option {
        Some(o) => select_values(o)
            .into_iter()
            .map(|v| ListedModel {
                name: v.name.unwrap_or_else(|| v.value.clone()),
                id: v.value,
                description: v.description,
            })
            .collect(),
        None => session
            .models
            .iter()
            .flat_map(|m| m.available_models.iter().flatten())
            .map(|m| ListedModel {
                id: m.model_id.clone(),
                name: m.name.clone().unwrap_or_else(|| m.model_id.clone()),
                description: m.description.clone(),
            })
            .collect(),
    };
    let effort = effort_option(session);
    ModelList {
        models,
        current: current_model(session),
        efforts: effort
            .as_ref()
            .map(|e| select_values(e).into_iter().map(|v| v.value).collect())
            .unwrap_or_default(),
        default_effort: current(effort.as_ref()),
    }
}
