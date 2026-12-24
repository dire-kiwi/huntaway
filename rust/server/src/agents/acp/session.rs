//! What an agent's session offers: its models, efforts and modes, and how each is chosen. A session is the answer to
//! `session/new`, and to what goes on with one.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::agents::codex::items::list;
use crate::agents::models::{is_claude, is_codex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Config {
        id: String,
        value: String,
    },
    Model(String),
    Mode(String),
    /// The agent hasn't what was asked for.
    Unavailable(String),
    None,
}
fn config(option: &Value, value: &str) -> Choice {
    Choice::Config { id: option["id"].as_str().unwrap_or_default().into(), value: value.into() }
}

fn selects(session: &Value) -> impl Iterator<Item = &Value> {
    let is_select = |o: &&Value| o["id"].is_string() && (o["type"].is_null() || o["type"] == "select");
    list(&session["configOptions"]).iter().filter(is_select)
}
/// An option's values, out of their groups.
fn values(option: &Value) -> Vec<&Value> {
    let one = |o: &'_ Value| o["value"].is_string();
    let grouped = |o: &&Value| o["options"].is_array() && o.get("value").is_none();
    let all = list(&option["options"]).iter();
    all.flat_map(|o| if grouped(&o) { list(&o["options"]).iter().collect() } else { vec![o] }).filter(|o| one(o)).collect()
}
fn offers(option: &Value, value: &str) -> bool {
    values(option).iter().any(|v| v["value"] == value)
}
fn of_category<'a>(session: &'a Value, category: &str) -> Option<&'a Value> {
    selects(session).find(|o| o["category"] == category)
}
fn model_option(session: &Value) -> Option<&Value> {
    selects(session).find(|o| o["id"] == "model").or_else(|| of_category(session, "model"))
}
fn effort_option(session: &Value) -> Option<&Value> {
    of_category(session, "thought_level")
}
fn current(option: Option<&Value>) -> Option<&str> {
    option?["currentValue"].as_str()
}

pub fn model_choice(session: &Value, wanted: Option<&str>) -> Choice {
    let Some(wanted) = wanted.filter(|w| !w.is_empty()) else { return Choice::None };
    // A model of another agent's is what the board picked before the task came to this one.
    let missing = || if is_claude(wanted) || is_codex(wanted) { Choice::None } else { Choice::Unavailable(format!("the model {wanted}")) };
    if let Some(option) = model_option(session) {
        return match current(Some(option)) {
            Some(now) if now == wanted => Choice::None,
            _ if offers(option, wanted) => config(option, wanted),
            _ => missing(),
        };
    }
    let models = &session["models"];
    if models["currentModelId"] == wanted {
        return Choice::None;
    }
    if list(&models["availableModels"]).iter().any(|m| m["modelId"] == wanted) { Choice::Model(wanted.into()) } else { missing() }
}
pub fn effort_choice(session: &Value, wanted: Option<&str>) -> Choice {
    let (Some(wanted), Some(option)) = (wanted.filter(|w| !w.is_empty()), effort_option(session)) else { return Choice::None };
    if current(Some(option)) == Some(wanted) {
        return Choice::None;
    }
    if offers(option, wanted) { config(option, wanted) } else { Choice::Unavailable(format!("the effort {wanted}")) }
}

const FULL: [&str; 4] = ["yolo", "bypassPermissions", "full-access", "full_access"];
/// What agents call a permission mode of the board's, the best first.
fn mode_names(mode: &str) -> &'static [&'static str] {
    match mode {
        "bypassPermissions" => &FULL,
        "auto" => &["auto", "default"],
        "acceptEdits" => &["auto_edit", "acceptEdits", "accept-edits", "default"],
        "plan" => &["plan", "default"],
        _ => &["default"],
    }
}
pub fn full_access(mode: &str) -> bool {
    mode == "bypassPermissions"
}
pub fn current_mode(session: &Value) -> Option<&str> {
    current(of_category(session, "mode")).or_else(|| session["modes"]["currentModeId"].as_str())
}
/// Whether a session in this mode does all without asking.
pub fn asks_nothing(mode: Option<&str>) -> bool {
    mode.is_some_and(|m| FULL.contains(&m))
}
pub fn reports_modes(session: &Value) -> bool {
    of_category(session, "mode").is_some() || !list(&session["modes"]["availableModes"]).is_empty()
}
pub fn mode_choice(session: &Value, mode: &str) -> Choice {
    let names = mode_names(mode);
    let unavailable = || Choice::Unavailable(format!("a mode for the board's {mode}"));
    if let Some(option) = of_category(session, "mode") {
        return match names.iter().find(|n| offers(option, n)) {
            None => unavailable(),
            Some(name) if current(Some(option)) == Some(name) => Choice::None,
            Some(name) => config(option, name),
        };
    }
    let available = list(&session["modes"]["availableModes"]);
    if available.is_empty() {
        return Choice::None;
    }
    match names.iter().find(|n| available.iter().any(|m| m["id"] == **n)) {
        None => unavailable(),
        Some(name) if session["modes"]["currentModeId"] == *name => Choice::None,
        Some(name) => Choice::Mode((*name).into()),
    }
}

pub fn current_model(session: &Value) -> Option<&str> {
    current(model_option(session)).or_else(|| session["models"]["currentModelId"].as_str())
}
/// Notes in a session that an option has a value now.
pub fn set_value(session: &mut Value, id: &str, value: &str) {
    for option in session["configOptions"].as_array_mut().into_iter().flatten().filter(|o| o["id"] == id) {
        option["currentValue"] = json!(value);
    }
}

/// The models and efforts a session offers.
pub fn listing(session: &Value) -> Value {
    let model = |id: &Value, m: &Value| json!({"id": id, "name": m["name"].as_str().or(id.as_str()), "description": m["description"]});
    let models: Vec<Value> = match model_option(session) {
        Some(option) => values(option).into_iter().map(|v| model(&v["value"], v)).collect(),
        None => list(&session["models"]["availableModels"]).iter().map(|m| model(&m["modelId"], m)).collect(),
    };
    let effort = effort_option(session);
    let efforts: Vec<&Value> = effort.map(values).unwrap_or_default().into_iter().map(|v| &v["value"]).collect();
    json!({"models": models, "current": current_model(session), "efforts": efforts, "default_effort": current(effort)})
}

/// The lightest model a session offers that isn't an old one, for titles; none when it says of none that it is light.
pub fn cheap_model(session: &Value) -> Option<String> {
    static CHEAP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:flash|haiku|mini|nano|lite|small|spark|fast|faster|affordable|efficient|cheap|cheaper|lightweight)\b").expect("a pattern")
    });
    static LITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:lite|nano)\b").expect("a pattern"));
    static OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:older|legacy|deprecated|previous)\b").expect("a pattern"));
    let all = listing(session);
    let says = |m: &Value| ["id", "name", "description"].map(|k| m[k].as_str().unwrap_or_default()).join(" ").replace('_', " ");
    let rank = |m: &&Value| (OLD.is_match(&says(m)), !LITE.is_match(&says(m)), m["id"] != all["current"]);
    let best = list(&all["models"]).iter().filter(|m| CHEAP.is_match(&says(m))).min_by_key(rank)?;
    best["id"].as_str().map(str::to_owned)
}
pub fn lowest_effort(session: &Value) -> Option<String> {
    let all = listing(session);
    let efforts: Vec<&str> = list(&all["efforts"]).iter().filter_map(Value::as_str).collect();
    let low = ["none", "minimal", "low"].into_iter().find(|e| efforts.contains(e));
    low.or_else(|| efforts.first().copied()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(id: &str, category: &str, now: &str, options: Value) -> Value {
        json!({"id": id, "category": category, "type": "select", "currentValue": now, "options": options})
    }
    fn plain(ids: &[&str]) -> Value {
        ids.iter().map(|id| json!({"value": id})).collect()
    }
    fn modes(now: &str, ids: &[&str]) -> Value {
        json!({"modes": {"currentModeId": now, "availableModes": ids.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()}})
    }
    fn session() -> Value {
        let models = json!([{"value": "flash", "name": "Flash"}, {"group": "pro", "options": [{"value": "pro", "name": "Pro", "description": "Big"}]}]);
        let mut session = modes("default", &["default", "auto_edit", "yolo"]);
        session["configOptions"] = json!([select("model", "model", "flash", models), select("thinking", "thought_level", "low", plain(&["low", "high"])), "x"]);
        session
    }
    fn set(id: &str, value: &str) -> Choice {
        Choice::Config { id: id.into(), value: value.into() }
    }

    #[test]
    fn models_and_efforts_are_chosen_when_offered() {
        let s = session();
        assert_eq!((model_choice(&s, Some("pro")), model_choice(&s, Some("flash"))), (set("model", "pro"), Choice::None));
        assert_eq!(model_choice(&s, Some("gemini-9")), Choice::Unavailable("the model gemini-9".into()));
        assert!(["opus", "claude-sonnet-4-5", "gpt-5.1", "o3"].iter().all(|m| model_choice(&s, Some(m)) == Choice::None));
        let own = json!({"configOptions": [select("model", "model", "pro", plain(&["claude-opus-4-6"]))]});
        assert_eq!(model_choice(&own, Some("claude-opus-4-6")), set("model", "claude-opus-4-6"));
        let older = json!({"models": {"currentModelId": "a", "availableModels": [{"modelId": "a"}, {"modelId": "b"}]}});
        assert_eq!(model_choice(&older, Some("b")), Choice::Model("b".into()));
        assert_eq!((effort_choice(&s, Some("high")), effort_choice(&json!({}), Some("high"))), (set("thinking", "high"), Choice::None));
        let models = json!([{"id": "flash", "name": "Flash", "description": null}, {"id": "pro", "name": "Pro", "description": "Big"}]);
        assert_eq!(listing(&s), json!({"models": models, "current": "flash", "efforts": ["low", "high"], "default_effort": "low"}));
    }

    #[test]
    fn a_mode_is_the_agents_nearest_to_the_boards() {
        let s = session();
        let of = |s: &Value, mode: &str| mode_choice(s, mode);
        assert_eq!((of(&s, "bypassPermissions"), of(&s, "acceptEdits")), (Choice::Mode("yolo".into()), Choice::Mode("auto_edit".into())));
        assert!(["plan", "default", "dontAsk"].iter().all(|m| of(&s, m) == Choice::None));
        let agy = json!({"configOptions": [select("mode", "mode", "default", plain(&["default", "accept-edits", "auto", "plan"]))]});
        assert_eq!((of(&agy, "auto"), of(&agy, "acceptEdits"), of(&agy, "plan")), (set("mode", "auto"), set("mode", "accept-edits"), set("mode", "plan")));
        assert_eq!(of(&modes("yolo", &["default", "yolo"]), "plan"), Choice::Mode("default".into()));
        assert_eq!(of(&modes("yolo", &["yolo", "code"]), "plan"), Choice::Unavailable("a mode for the board's plan".into()));
        assert_eq!(of(&json!({}), "plan"), Choice::None);
    }

    #[test]
    fn titles_take_the_lightest_model() {
        let with = |now: &str, all: Value| json!({"configOptions": [select("model", "model", now, all)]});
        let first = with("gemini-4-neon", plain(&["gemini-4-neon", "gemini-3-flash", "gemini-3-flash_lite"]));
        assert_eq!(cheap_model(&first).as_deref(), Some("gemini-3-flash_lite"));
        let mut all = plain(&["gemini-3-pro", "gemini-2.5-flash-lite", "gemini-3-flash", "claude-haiku-4-5"]);
        all[1]["description"] = json!("Older lightweight model");
        assert_eq!(cheap_model(&with("gemini-3-pro", all)).as_deref(), Some("gemini-3-flash"));
        assert_eq!((cheap_model(&with("a", plain(&["a", "gemini-3-pro"]))), cheap_model(&json!({}))), (None, None));
        let lowest = |ids: &[&str]| lowest_effort(&json!({"configOptions": [select("t", "thought_level", "", plain(ids))]}));
        assert_eq!((lowest(&["high", "low", "none"]).as_deref(), lowest(&["medium", "high"]).as_deref(), lowest(&[])), (Some("none"), Some("medium"), None));
    }
}
