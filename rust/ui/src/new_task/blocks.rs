//! What stops a new task being created as its text has it, and the models it waits for (newTask/blocks.ts).

use huntaway_client::board::HostItem;
use huntaway_protocol::domain::{Agent, Project};

use super::ConfigModels;
use crate::harnesses::{self as hn, Harness, HarnessWord};
use crate::tokens::Token;

/// What can't be made a task for each of several harnesses (`fanoutBlock`). A group task coordinates its group's work,
/// so it takes one, unless it has labels: then they write documents to compare. `worktrees` is the project whose tasks
/// each need a worktree.
pub(super) fn fanout(
    fanout: bool,
    plain_group: bool,
    worktrees: Option<&HostItem<Project>>,
) -> Option<String> {
    if !fanout {
        return None;
    }
    if plain_group {
        return Some("A group task has one agent, so it takes one model.".into());
    }
    worktrees.filter(|p| !p.is_git).map(|p| {
        format!(
            "{} isn't a git repository, so its tasks can't each have their own worktree: pick one model, or make it a scratch task.",
            p.name
        )
    })
}

/// What the text asks of the configs' models.
pub(super) struct Asked<'a> {
    pub tokens: &'a [Token],
    pub effort: Option<&'a str>,
    pub runs: &'a [Harness],
    pub vocab: &'a [HarnessWord],
    /// The configs (id, name, agent) it can run with, and the one picked.
    pub configs: &'a [(String, String, Agent)],
    pub config: &'a str,
    pub discovered: &'a ConfigModels,
}

/// What the text says that waits for a Codex or ACP config's models (`modelsBlock`), and whether they're still loading:
/// which model a `!` that names none yet is (so a harness isn't left out, with its token sent as text); which config a
/// `!` names a model of, when a config of the same agent before it may have the model too (so it doesn't depend on which
/// answers first); and whether the effort picked is one a harness's model takes. If they couldn't be fetched, it says so.
pub(super) fn models(asked: &Asked) -> (bool, Option<String>) {
    let Asked {
        tokens,
        effort,
        runs,
        vocab,
        configs,
        config,
        discovered,
    } = *asked;
    let unknown: Vec<&Token> = tokens
        .iter()
        .filter(|t| t.prefix == "!" && t.value.is_none())
        .collect();
    let as_text = unknown
        .iter()
        .map(|t| format!("!{}", t.word))
        .collect::<Vec<_>>()
        .join(", ");
    let rank = |id: &str| {
        if id == config {
            -1
        } else {
            configs
                .iter()
                .position(|c| c.0 == id)
                .map_or(-1, |i| i as i64)
        }
    };
    let harness_of =
        |v: &Option<String>| v.as_ref().and_then(|v| vocab.iter().find(|w| &w.word == v));
    let claimable = |c: &(String, String, Agent)| -> Vec<&Token> {
        tokens
            .iter()
            .filter(|t| {
                let Some(w) = (t.prefix == "!").then(|| harness_of(&t.value)).flatten() else {
                    return false;
                };
                let agent = configs
                    .iter()
                    .find(|x| x.0 == w.harness.config)
                    .map(|x| x.2);
                let plain = w.word.eq_ignore_ascii_case(&w.harness.model)
                    || hn::CODEX_MODEL_ALIASES.contains(&w.word.as_str());
                !w.harness.model.is_empty()
                    && plain
                    && agent == Some(c.2)
                    && rank(&c.0) < rank(&w.harness.config)
            })
            .collect()
    };
    let effort_waits =
        |c: &(String, String, Agent)| effort.is_some() && runs.iter().any(|h| h.config == c.0);
    let waits_for = |c: &(String, String, Agent)| {
        !unknown.is_empty() || !claimable(c).is_empty() || effort_waits(c)
    };
    let loading_for: Vec<&(String, String, Agent)> = configs
        .iter()
        .filter(|c| discovered.loading.contains(&c.0) && waits_for(c))
        .collect();
    let failed_for: Vec<(&(String, String, Agent), String)> = discovered
        .failed
        .iter()
        .filter_map(|(id, e)| {
            configs
                .iter()
                .find(|c| &c.0 == id)
                .filter(|c| waits_for(c))
                .map(|c| (c, e.clone()))
        })
        .collect();
    let names = |cs: &[&(String, String, Agent)]| {
        cs.iter()
            .map(|c| c.1.clone())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let claimed = |cs: &[&(String, String, Agent)]| {
        let mut out: Vec<String> = vec![];
        for c in cs {
            for t in claimable(c) {
                let w = format!("!{}", t.word);
                if !out.contains(&w) {
                    out.push(w);
                }
            }
        }
        out.join(", ")
    };
    let qualified = |cs: &[&(String, String, Agent)]| {
        let mut out: Vec<String> = vec![];
        for c in cs {
            for t in claimable(c) {
                if let Some(h) = harness_of(&t.value)
                    && let Some(w) = vocab.iter().find(|x| {
                        x.harness == h.harness && !x.word.eq_ignore_ascii_case(&h.harness.model)
                    })
                {
                    let w = format!("!{}", w.word);
                    if !out.contains(&w) {
                        out.push(w);
                    }
                }
            }
        }
        out.join(", ")
    };
    let unknown_words = |cs: &[&(String, String, Agent)]| {
        if !unknown.is_empty() {
            format!("which {as_text} is")
        } else if !claimed(cs).is_empty() {
            format!(
                "whether {} {} too",
                if cs.len() > 1 { "they have" } else { "it has" },
                claimed(cs)
            )
        } else {
            format!(
                "whether {} {} effort",
                if cs.len() > 1 {
                    "they take"
                } else {
                    "it takes"
                },
                effort.unwrap_or_default()
            )
        }
    };
    let take_out = |cs: &[&(String, String, Agent)]| {
        if !unknown.is_empty() {
            "it out".to_string()
        } else if !claimed(cs).is_empty() {
            format!(
                "{} out, or name its config ({})",
                claimed(cs),
                qualified(cs)
            )
        } else {
            "the effort out".to_string()
        }
    };
    let loading = !loading_for.is_empty();
    let block = if loading {
        Some(format!(
            "Loading {}'s models, to see {}…",
            names(&loading_for),
            unknown_words(&loading_for)
        ))
    } else if !failed_for.is_empty() {
        let cs: Vec<&(String, String, Agent)> = failed_for.iter().map(|(c, _)| *c).collect();
        Some(format!(
            "Couldn't load {}'s models ({}), so there's no telling {}: take {}, or open the dialog again to try again.",
            names(&cs),
            failed_for[0].1,
            unknown_words(&cs),
            take_out(&cs)
        ))
    } else {
        None
    };
    (loading, block)
}
