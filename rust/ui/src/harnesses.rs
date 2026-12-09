//! The agents a new task's prompt can go to (layout/harnesses.ts, IA-227; HE-141): each `!` token in the new task
//! dialog names a harness, an agent config (Claude Code, Codex or an ACP agent) and one of its models, and the dialog
//! makes a task for each. `!opus !gpt-5.5` makes two tasks from one prompt. Pure: the dialog gives the configs' models.

use huntaway_protocol::domain::{Agent, Effort};
use serde_json::Value;

/// Claude's model aliases (`MODEL_ALIASES`).
pub const MODEL_ALIASES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
/// The board's efforts (`EFFORTS`).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// Codex's family aliases, each naming its latest numbered release.
pub const CODEX_MODEL_ALIASES: [&str; 4] = ["sol", "astra", "terra", "luna"];

/// A model a Codex or ACP config lists (`AgentModel`).
#[derive(Clone, Debug, PartialEq)]
pub struct AgentModel {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub efforts: Vec<String>,
}

impl AgentModel {
    /// `configs.models`' answer.
    pub fn list(answer: &Value) -> Vec<AgentModel> {
        answer
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| AgentModel {
                id: m["id"].as_str().unwrap_or_default().into(),
                name: m["name"].as_str().unwrap_or_default().into(),
                is_default: m["is_default"].as_bool() == Some(true),
                efforts: m["efforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.as_str().map(str::to_owned))
                    .collect(),
            })
            .collect()
    }
}

/// An agent config the task can run with, and the models it offers.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessConfig {
    pub id: String,
    pub name: String,
    pub agent: Agent,
    pub models: Vec<(String, String)>,
}

/// A config and its model: blank for the model it inherits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Harness {
    pub config: String,
    pub model: String,
}

/// A word `!` takes, and the harness it names.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessWord {
    pub word: String,
    pub harness: Harness,
    pub label: String,
}

/// Whether a config's agent lists its own models (Codex, an ACP agent) rather than taking Claude's aliases.
pub fn lists_models(agent: Agent) -> bool {
    agent != Agent::Claude
}

/// Whether `m` is one of Claude's models (`isClaudeModel`).
pub fn is_claude_model(m: &str) -> bool {
    let v = m.trim().to_lowercase();
    MODEL_ALIASES.contains(&v.as_str())
        || v == "default"
        || v == "opusplan"
        || v.starts_with("claude")
}

/// The options a config's model picker has (`modelOptions`): Claude's aliases, or the models it lists.
pub fn model_options(agent: Agent, models: Option<&[AgentModel]>) -> Vec<(String, String)> {
    if lists_models(agent) {
        models
            .unwrap_or_default()
            .iter()
            .map(|m| {
                (
                    m.id.clone(),
                    if m.name.is_empty() {
                        m.id.clone()
                    } else {
                        m.name.clone()
                    },
                )
            })
            .collect()
    } else {
        MODEL_ALIASES
            .iter()
            .map(|m| {
                let mut l = m.to_string();
                l[..1].make_ascii_uppercase();
                (m.to_string(), l)
            })
            .collect()
    }
}

/// The model a new task in a config that lists its own runs with (`ownModelPick`): the pick, unless it is Claude's and
/// the config doesn't list it (a pick left from a Claude config).
pub fn own_model_pick<'a>(model: &'a str, models: Option<&[AgentModel]>) -> &'a str {
    let listed = models.unwrap_or_default().iter().any(|m| m.id == model);
    if is_claude_model(model) && !listed {
        ""
    } else {
        model
    }
}

/// The efforts to offer (`effortOptions`): Claude's, or those the model (or its default) takes, in its order: only the
/// board's own (`Effort`, with Codex's `minimal` and `ultra`), as a task can't carry another.
pub fn effort_options(
    agent: Option<Agent>,
    models: Option<&[AgentModel]>,
    model: &str,
) -> Vec<String> {
    let all = || EFFORTS.iter().map(|e| e.to_string()).collect::<Vec<_>>();
    let Some(models) = models.filter(|m| !m.is_empty() && agent.is_some_and(lists_models)) else {
        return all();
    };
    let m = models
        .iter()
        .find(|x| x.id == model)
        .or_else(|| models.iter().find(|x| x.is_default))
        .or(models.first());
    match m {
        Some(m) if !m.efforts.is_empty() => m
            .efforts
            .iter()
            .filter(|e| Effort::ALL.iter().any(|x| x.as_str() == e.as_str()))
            .cloned()
            .collect(),
        _ => all(),
    }
}

/// The model a thread inherits, as its agent sees it (`inheritedModel`): Codex and ACP agents skip Claude's.
pub fn inherited_model(
    agent: Option<Agent>,
    models: Option<&[AgentModel]>,
    candidates: &[Option<String>],
) -> Option<String> {
    let own = agent.is_some_and(lists_models);
    if let Some(m) = candidates
        .iter()
        .flatten()
        .find(|m| !m.trim().is_empty() && !(own && is_claude_model(m)))
    {
        return Some(m.clone());
    }
    if own {
        models
            .and_then(|ms| ms.iter().find(|m| m.is_default))
            .map(|m| m.id.clone())
    } else {
        None
    }
}

/// Whether `id` is a numbered release of family `alias` (`gpt-6.1-sol`).
fn release_of(id: &str, alias: &str) -> bool {
    let id = id.to_lowercase();
    let Some(rest) = id.strip_prefix("gpt-") else {
        return false;
    };
    let Some(num) = rest.strip_suffix(&format!("-{alias}")) else {
        return false;
    };
    !num.is_empty()
        && num
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Compares ids as `localeCompare(…, { numeric: true })` does: runs of digits by their value.
fn numeric_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| {
        let mut out: Vec<(bool, String)> = vec![];
        for c in s.chars() {
            let d = c.is_ascii_digit();
            match out.last_mut() {
                Some((dd, run)) if *dd == d => run.push(c),
                _ => out.push((d, c.to_string())),
            }
        }
        out
    };
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(&pb) {
        let o = if x.0 && y.0 {
            x.1.parse::<u64>()
                .unwrap_or(0)
                .cmp(&y.1.parse::<u64>().unwrap_or(0))
        } else {
            x.1.to_lowercase().cmp(&y.1.to_lowercase())
        };
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

/// A config's models as words, with Codex's family aliases naming their latest release.
fn model_words(c: &HarnessConfig) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = c
        .models
        .iter()
        .map(|(id, l)| (id.clone(), id.clone(), l.clone()))
        .collect();
    if c.agent != Agent::Codex {
        return out;
    }
    for alias in CODEX_MODEL_ALIASES {
        let mut releases: Vec<&(String, String)> = c
            .models
            .iter()
            .filter(|(id, _)| release_of(id, alias))
            .collect();
        releases.sort_by(|a, b| numeric_cmp(&b.0, &a.0));
        if let Some((id, _)) = releases.first()
            && !out.iter().any(|(_, w, _)| w.eq_ignore_ascii_case(alias))
        {
            let mut a = alias.to_string();
            a[..1].make_ascii_uppercase();
            out.push((
                id.clone(),
                alias.to_string(),
                format!("{a} (latest · {id})"),
            ));
        }
    }
    out
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let t = out.trim_matches('-').to_string();
    if t.is_empty() { "config".into() } else { t }
}

/// The words `!` takes, in the order they're offered (`harnessWords`).
pub fn harness_words(
    configs: &[HarnessConfig],
    selected: &str,
    default_word: &str,
) -> Vec<HarnessWord> {
    let Some(sel) = configs
        .iter()
        .find(|c| c.id == selected)
        .or(configs.first())
    else {
        return vec![];
    };
    let many = configs.len() > 1;
    let named = |c: &HarnessConfig, what: &str| {
        if many {
            format!("{what} · {}", c.name)
        } else {
            what.to_owned()
        }
    };
    let mut order: Vec<&HarnessConfig> = vec![sel];
    order.extend(configs.iter().filter(|c| c.id != sel.id));
    let slugs: Vec<String> = configs.iter().map(|c| slug(&c.name)).collect();
    let config_word = |c: &HarnessConfig| {
        let i = configs.iter().position(|x| x.id == c.id).unwrap_or(0);
        let own = &slugs[i];
        if slugs.iter().filter(|s| *s == own).count() > 1 {
            format!("{own}-{}", i + 1)
        } else {
            own.clone()
        }
    };
    let mut out: Vec<HarnessWord> = vec![];
    let mut add = |word: String, harness: Harness, label: String| {
        if !out.iter().any(|x| x.word.eq_ignore_ascii_case(&word)) {
            out.push(HarnessWord {
                word,
                harness,
                label,
            });
        }
    };
    add(
        default_word.into(),
        Harness {
            config: sel.id.clone(),
            model: String::new(),
        },
        named(sel, "Default model"),
    );
    for c in &order {
        for (id, w, l) in model_words(c) {
            add(
                w,
                Harness {
                    config: c.id.clone(),
                    model: id,
                },
                named(c, &l),
            );
        }
    }
    if many {
        for c in &order {
            for (id, w, l) in model_words(c) {
                let shared = configs.iter().any(|o| {
                    o.id != c.id
                        && (o.agent == c.agent
                            || o.models.iter().any(|(x, _)| x.eq_ignore_ascii_case(&id)))
                });
                if shared {
                    add(
                        format!("{w}.{}", config_word(c)),
                        Harness {
                            config: c.id.clone(),
                            model: id,
                        },
                        named(c, &l),
                    );
                }
            }
        }
        for c in &order {
            add(
                config_word(c),
                Harness {
                    config: c.id.clone(),
                    model: String::new(),
                },
                named(c, "Default model"),
            );
        }
    }
    out
}

/// The harness each word names, once each, in the order they're given (`harnessesOf`).
pub fn harnesses_of(words: &[HarnessWord], given: &[String]) -> Vec<Harness> {
    let mut out: Vec<Harness> = vec![];
    for g in given {
        if let Some(w) = words.iter().find(|x| x.word.eq_ignore_ascii_case(g))
            && !out.contains(&w.harness)
        {
            out.push(w.harness.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codex(id: &str, name: &str, models: &[&str]) -> HarnessConfig {
        HarnessConfig {
            id: id.into(),
            name: name.into(),
            agent: Agent::Codex,
            models: models
                .iter()
                .map(|m| (m.to_string(), m.to_string()))
                .collect(),
        }
    }

    #[test]
    fn words_name_models_aliases_and_configs() {
        let claude = HarnessConfig {
            id: "c".into(),
            name: "Claude".into(),
            agent: Agent::Claude,
            models: model_options(Agent::Claude, None),
        };
        let a = codex("a", "Work", &["gpt-5.5", "gpt-6-sol", "gpt-6.1-sol"]);
        let b = codex("b", "Personal", &["gpt-5.5"]);
        let words = harness_words(&[a.clone(), b.clone(), claude], "a", "default");
        let find = |w: &str| {
            words
                .iter()
                .find(|x| x.word == w)
                .map(|x| x.harness.clone())
        };
        assert_eq!(
            find("gpt-5.5"),
            Some(Harness {
                config: "a".into(),
                model: "gpt-5.5".into()
            })
        );
        assert_eq!(
            find("gpt-5.5.personal"),
            Some(Harness {
                config: "b".into(),
                model: "gpt-5.5".into()
            })
        );
        assert_eq!(
            find("sol"),
            Some(Harness {
                config: "a".into(),
                model: "gpt-6.1-sol".into()
            })
        );
        assert_eq!(
            find("opus"),
            Some(Harness {
                config: "c".into(),
                model: "opus".into()
            })
        );
        assert_eq!(
            find("personal"),
            Some(Harness {
                config: "b".into(),
                model: String::new()
            })
        );
        assert!(
            words
                .iter()
                .any(|w| w.label == "Sol (latest · gpt-6.1-sol) · Work")
        );
    }

    #[test]
    fn efforts_and_inherited_models() {
        let m = vec![AgentModel {
            id: "x".into(),
            name: "x".into(),
            is_default: true,
            efforts: ["none", "minimal", "low", "max", "ultra"]
                .map(String::from)
                .into(),
        }];
        assert_eq!(
            effort_options(Some(Agent::Codex), Some(&m), "x"),
            ["minimal", "low", "max", "ultra"]
        );
        assert_eq!(own_model_pick("opus", Some(&m)), "");
        assert_eq!(own_model_pick("x", Some(&m)), "x");
        assert_eq!(own_model_pick("gpt-5.4-mini", None), "gpt-5.4-mini");
        assert_eq!(effort_options(Some(Agent::Claude), None, "opus").len(), 5);
        assert_eq!(
            inherited_model(Some(Agent::Codex), Some(&m), &[Some("opus".into())]).as_deref(),
            Some("x")
        );
        assert_eq!(
            inherited_model(Some(Agent::Codex), Some(&m), &[Some("gpt-5.4-mini".into())])
                .as_deref(),
            Some("gpt-5.4-mini")
        );
    }
}
