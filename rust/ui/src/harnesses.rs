//! The agents a new task's prompt can go to (layout/harnesses.ts, IA-227): each `!` token in the new task dialog names
//! a harness, an agent config (Claude Code, Codex or an ACP agent) and one of its models, and the dialog makes a task
//! for each. `!opus !gpt-5.5` makes two tasks from one prompt.

use huntaway_protocol::domain::Agent;

/// An agent config the task can run with, and the models it offers (`HarnessConfig`).
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessConfig {
    pub id: String,
    pub name: String,
    pub agent: Agent,
    /// `(id, label)`.
    pub models: Vec<(String, String)>,
}

/// A config and its model: blank for the model it inherits (from the project, profile or host).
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

/// Codex's family aliases: each names its latest listed numbered release.
pub const CODEX_MODEL_ALIASES: [&str; 4] = ["sol", "astra", "terra", "luna"];

/// `(id, word, label)` of each model a config offers by a word: its models by their ids, and for Codex the family
/// aliases (only numbered releases of the exact family count; variants and previews keep their full ids).
fn model_words(c: &HarnessConfig) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = c
        .models
        .iter()
        .map(|(id, label)| (id.clone(), id.clone(), label.clone()))
        .collect();
    if c.agent != Agent::Codex {
        return out;
    }
    for alias in CODEX_MODEL_ALIASES {
        let release = |id: &str| -> Option<Vec<u64>> {
            let rest = id.to_lowercase();
            let rest = rest.strip_prefix("gpt-")?;
            let version = rest.strip_suffix(&format!("-{alias}"))?;
            version.split('.').map(|n| n.parse::<u64>().ok()).collect()
        };
        let latest = c
            .models
            .iter()
            .filter_map(|(id, _)| release(id).map(|v| (v, id)))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, id)| id.clone());
        if let Some(latest) = latest
            && !out.iter().any(|(_, w, _)| w.eq_ignore_ascii_case(alias))
        {
            let mut name = alias.to_owned();
            name[..1].make_ascii_uppercase();
            out.push((
                latest.clone(),
                alias.to_owned(),
                format!("{name} (latest · {latest})"),
            ));
        }
    }
    out
}

/// A config's name as a word (`slug`).
fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in s.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(ch);
        } else {
            dash = true;
        }
    }
    if out.is_empty() { "config".into() } else { out }
}

/// The words `!` takes, in the order they're offered (`harnessWords`): `default_word` for the default model in the
/// `selected` config; the selected config's models by their ids; the other configs' models by their ids too, where no
/// config before them has the id; and, for a model more than one config has (or may have: another config of the same
/// agent), `<model>.<config>` for each (`opus.work`). A config's name alone (`!codex`) names it with its default
/// model, unless a model has that id.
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
    let order: Vec<&HarnessConfig> = std::iter::once(sel)
        .chain(configs.iter().filter(|c| c.id != sel.id))
        .collect();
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
        default_word.to_owned(),
        Harness {
            config: sel.id.clone(),
            model: String::new(),
        },
        named(sel, "Default model"),
    );
    for c in &order {
        for (id, word, label) in model_words(c) {
            add(
                word,
                Harness {
                    config: c.id.clone(),
                    model: id,
                },
                named(c, &label),
            );
        }
    }
    if many {
        for c in &order {
            for (id, word, label) in model_words(c) {
                // Another config has it too, or may have (another of the same agent, whose models may not be known yet).
                let shared = configs.iter().any(|o| {
                    o.id != c.id
                        && (o.agent == c.agent
                            || o.models.iter().any(|(x, _)| x.eq_ignore_ascii_case(&id)))
                });
                if shared {
                    add(
                        format!("{word}.{}", config_word(c)),
                        Harness {
                            config: c.id.clone(),
                            model: id,
                        },
                        named(c, &label),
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

    fn config(id: &str, name: &str, agent: Agent, models: &[(&str, &str)]) -> HarnessConfig {
        HarnessConfig {
            id: id.into(),
            name: name.into(),
            agent,
            models: models
                .iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect(),
        }
    }

    fn claude(id: &str, name: &str) -> HarnessConfig {
        config(
            id,
            name,
            Agent::Claude,
            &[("opus", "Opus"), ("sonnet", "Sonnet")],
        )
    }

    #[test]
    fn one_config_offers_its_models_unnamed() {
        let words = harness_words(&[claude("c", "Claude")], "c", "default");
        let w: Vec<(&str, &str)> = words
            .iter()
            .map(|w| (w.word.as_str(), w.label.as_str()))
            .collect();
        assert_eq!(
            w,
            [
                ("default", "Default model"),
                ("opus", "Opus"),
                ("sonnet", "Sonnet")
            ]
        );
    }

    #[test]
    fn several_configs_name_their_config_and_qualify_what_they_share() {
        let acp = config(
            "g",
            "Antigravity",
            Agent::Acp,
            &[("gemini-3-pro", "Gemini 3 Pro")],
        );
        let words = harness_words(
            &[claude("c", "Claude"), acp, claude("w", "Work")],
            "c",
            "default",
        );
        let find = |word: &str| words.iter().find(|w| w.word == word).cloned();
        assert_eq!(find("opus").unwrap().label, "Opus · Claude");
        assert_eq!(find("opus").unwrap().harness.config, "c");
        assert_eq!(
            find("gemini-3-pro").unwrap().label,
            "Gemini 3 Pro · Antigravity"
        );
        // Both Claude configs have opus: each by its config's word too.
        assert_eq!(find("opus.work").unwrap().harness.config, "w");
        assert_eq!(find("opus.claude").unwrap().harness.config, "c");
        assert!(find("gemini-3-pro.antigravity").is_none());
        // A config's word is its default model.
        assert_eq!(
            find("antigravity").unwrap().harness,
            Harness {
                config: "g".into(),
                model: String::new()
            }
        );
        assert_eq!(
            harnesses_of(&words, &["Opus".into(), "opus".into(), "work".into()]),
            [
                Harness {
                    config: "c".into(),
                    model: "opus".into()
                },
                Harness {
                    config: "w".into(),
                    model: String::new()
                }
            ]
        );
    }

    #[test]
    fn codex_family_aliases_name_the_latest_numbered_release() {
        let codex = config(
            "x",
            "Codex",
            Agent::Codex,
            &[
                ("gpt-5.4-sol", "GPT-5.4 Sol"),
                ("gpt-5.10-sol", "GPT-5.10 Sol"),
                ("gpt-5.10-sol-preview", "Preview"),
            ],
        );
        let words = harness_words(&[codex], "x", "default");
        let sol = words.iter().find(|w| w.word == "sol").unwrap();
        assert_eq!(sol.harness.model, "gpt-5.10-sol");
        assert_eq!(sol.label, "Sol (latest · gpt-5.10-sol)");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("My Work!"), "my-work");
        assert_eq!(slug("--"), "config");
    }
}
