//! Which agent config and model a task gets, from how an agent names them.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::agents::{models, offered};
use crate::app::App;
use crate::contract::types::{Agent, AgentConfig, Task};
use crate::error::Res;
use crate::mcp::{Told, no};
use crate::platform::text::some;
use crate::profiles::configs;
use crate::tasks::repo;

/// What is to be set; what isn't given stays as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picked {
    pub config: Option<String>,
    pub model: Option<Option<String>>,
}
impl Picked {
    fn model(model: Option<String>) -> Self {
        Self { config: None, model: Some(model) }
    }
}

/// What a pick is for.
pub struct Target<'a> {
    /// The configs its project or profile has, the default first.
    pub available: Vec<AgentConfig>,
    pub caller_config: Option<&'a str>,
    pub existing: Option<Existing<'a>>,
}
pub struct Existing<'a> {
    pub task: &'a Task,
    pub config: Option<AgentConfig>,
    /// It hasn't started on one yet.
    pub can_switch: bool,
}

pub fn available(c: &Connection, profile: &str, project: Option<&str>) -> Res<Vec<AgentConfig>> {
    let ids = repo::configs(c, profile, project)?;
    Ok(ids.iter().map(|id| configs::get(c, id)).collect::<Res<Vec<_>>>()?.into_iter().flatten().collect())
}

fn has_own_api(cfg: &AgentConfig) -> bool {
    cfg.agent == Agent::Claude && cfg.api_url.as_deref().and_then(some).is_some()
}
fn ordered<'a>(of: impl IntoIterator<Item = &'a AgentConfig>, prefer: &[Option<&str>]) -> Vec<&'a AgentConfig> {
    let mut all: Vec<&AgentConfig> = of.into_iter().collect();
    all.sort_by_key(|c| prefer.iter().position(|p| *p == Some(c.id.as_str())).unwrap_or(prefer.len()));
    all
}
fn listed(configs: &[AgentConfig]) -> String {
    let named: Vec<String> = configs.iter().map(|c| format!("{} ({}, {})", c.name, c.agent, c.id)).collect();
    if named.is_empty() { "none".into() } else { named.join(", ") }
}
/// Why a model can't run on a config.
fn unfit(cfg: &AgentConfig, model: &str) -> Option<String> {
    match cfg.agent {
        Agent::Codex if models::is_claude(model) => Some(format!("model \"{model}\" is a Claude model and can't run on Codex config \"{}\"", cfg.name)),
        Agent::Claude if !has_own_api(cfg) && models::is_codex(model) => {
            Some(format!("model \"{model}\" is a Codex model and can't run on Claude config \"{}\"", cfg.name))
        }
        _ => None,
    }
}
fn named_config<'a>(available: &'a [AgentConfig], name: &str, caller: Option<&str>) -> Told<&'a AgentConfig> {
    let by_agent = || ordered(available.iter().filter(|c| c.agent.as_str() == name.to_lowercase()), &[caller]).first().copied();
    let found = available.iter().find(|c| c.id == name).or_else(|| available.iter().find(|c| c.name.to_lowercase() == name.to_lowercase()));
    found.or_else(by_agent).ok_or_else(|| no(format!("unknown agent config \"{name}\" for this project/profile (available: {})", listed(available))))
}

/// The models that the configs offer, each asked once.
struct Offers<'a> {
    app: &'a App,
    asked: HashMap<String, Result<Vec<String>, String>>,
}
impl Offers<'_> {
    async fn of(&mut self, cfg: &AgentConfig) -> Result<Vec<String>, String> {
        if let Some(known) = self.asked.get(&cfg.id) {
            return known.clone();
        }
        let found = offered(self.app, cfg).await.map(|all| all.into_iter().map(|m| m.id).collect::<Vec<_>>());
        self.asked.insert(cfg.id.clone(), found.clone());
        found
    }
    /// The model as the config has it.
    async fn find(&mut self, cfg: &AgentConfig, model: &str) -> Option<String> {
        self.of(cfg).await.ok()?.into_iter().find(|m| m.eq_ignore_ascii_case(model))
    }
    async fn alias<'c>(&mut self, on: &[&'c AgentConfig], alias: &str) -> Told<(&'c AgentConfig, String)> {
        let (mut seen, mut why): (Vec<String>, _) = (vec![], None);
        for cfg in on {
            match self.of(cfg).await {
                Err(e) => why = Some(e),
                Ok(list) => {
                    if let Some(found) = models::latest_codex(&list, alias) {
                        return Ok((cfg, found.to_owned()));
                    }
                    let new: Vec<String> = list.into_iter().filter(|m| !seen.contains(m)).collect();
                    seen.extend(new);
                }
            }
        }
        Err(no(match why {
            _ if !seen.is_empty() => format!("no Codex model matches \"{alias}\" (available: {})", seen.join(", ")),
            Some(why) => format!("couldn't look up Codex models to resolve \"{alias}\" ({why}); pass a full model id like gpt-6.3-astra"),
            None => format!("no Codex model matches \"{alias}\"; pass a full model id like gpt-6.3-astra"),
        }))
    }
    async fn fixed(&mut self, cfg: &AgentConfig, model: &str, started: Option<&str>) -> Told<String> {
        if let Some(why) = unfit(cfg, model) {
            return Err(no(match started {
                Some(key) => format!("can't set model \"{model}\" on {key}: its agent has already started on {} (\"{}\")", cfg.agent, cfg.name),
                None => why,
            }));
        }
        match cfg.agent {
            Agent::Codex if models::is_codex_alias(model) => Ok(self.alias(&[cfg], model).await?.1),
            Agent::Acp => Ok(self.find(cfg, model).await.unwrap_or_else(|| model.to_owned())),
            _ => Ok(model.to_owned()),
        }
    }
    /// Whether a task that goes from one config to another keeps its model.
    async fn keeps(&mut self, from: Option<&AgentConfig>, to: &AgentConfig, model: &str) -> bool {
        if let Some(from) = from.filter(|f| f.agent == to.agent) {
            if has_own_api(from) && !has_own_api(to) {
                return models::is_claude(model);
            }
            if to.agent == Agent::Acp && from.id != to.id {
                return match self.of(to).await {
                    Ok(list) if !list.is_empty() => list.iter().any(|m| m.eq_ignore_ascii_case(model)),
                    _ => from.command == to.command,
                };
            }
            return unfit(to, model).is_none();
        }
        match to.agent {
            Agent::Claude => models::is_claude(model) || has_own_api(to),
            Agent::Codex => models::is_codex(model) || self.find(to, model).await.is_some(),
            Agent::Acp => self.find(to, model).await.is_some(),
        }
    }
    async fn first<'c>(&mut self, on: &[&'c AgentConfig], model: &str) -> Option<(&'c AgentConfig, String)> {
        for cfg in on {
            if let Some(found) = self.find(cfg, model).await {
                return Some((cfg, found));
            }
        }
        None
    }
}

pub async fn resolve(app: &App, target: &Target<'_>, config: Option<&str>, model: Option<&str>) -> Told<Picked> {
    let (config, model) = (config.map(str::trim), model.map(str::trim));
    match (config, model) {
        (None, None) => return Ok(Picked::default()),
        (None, Some("")) => return Ok(Picked::model(None)),
        _ => {}
    }
    let mut offers = Offers { app, asked: HashMap::new() };
    let available = &target.available;
    let existing = target.existing.as_ref();
    let default = available.first();
    let started = existing.filter(|e| !e.can_switch);
    let reset = existing.is_some() && config == Some("");
    let current = match existing {
        Some(Existing { task, config, .. }) if task.claude_config_id.is_some() => config.as_ref(),
        _ => default,
    };
    let own_model = existing.and_then(|e| e.task.model.as_deref()).and_then(some);
    let switched = |cfg: &AgentConfig, dropped: bool| Picked { config: Some(cfg.id.clone()), model: dropped.then_some(None) };
    let pick = |cfg: &AgentConfig, model: String| {
        let same = existing.is_some_and(|e| !reset && e.task.claude_config_id.as_ref() == Some(&cfg.id));
        Picked { config: (!same).then(|| cfg.id.clone()), model: Some(Some(model)) }
    };

    if let Some(name) = config {
        if let Some(e) = started {
            return Err(no(format!("can't change agent config on {}: its agent has already started", e.task.key)));
        }
        if !name.is_empty() {
            let chosen = named_config(available, name, target.caller_config)?;
            return match model {
                Some("") => Ok(switched(chosen, true)),
                Some(m) => Ok(Picked { config: Some(chosen.id.clone()), model: Some(Some(offers.fixed(chosen, m, None).await?)) }),
                None => {
                    let dropped = match &own_model {
                        Some(m) => !offers.keeps(current, chosen, m).await,
                        None => false,
                    };
                    Ok(switched(chosen, dropped))
                }
            };
        }
        if existing.is_some() && model.is_none_or(str::is_empty) {
            let dropped = match (model, default, &own_model) {
                (Some(_), ..) => true,
                (None, Some(default), Some(m)) => !offers.keeps(current, default, m).await,
                _ => false,
            };
            return Ok(Picked { config: default.map(|c| c.id.clone()), model: dropped.then_some(None) });
        }
    }
    let m = match model {
        None => return Ok(Picked::default()),
        Some("") => return Ok(Picked::model(None)),
        Some(m) => m,
    };

    if let Some(e) = started {
        let key = &e.task.key;
        return match current {
            Some(cfg) => Ok(Picked::model(Some(offers.fixed(cfg, m, Some(key)).await?))),
            None if models::is_codex(m) => Err(no(format!("can't set Codex model \"{m}\" on {key}: this project/profile has no Codex config"))),
            None => Ok(Picked::model(Some(m.into()))),
        };
    }

    let base = if reset { default } else { current };
    let prefer = [base.map(|c| c.id.as_str()), target.caller_config.filter(|_| !reset)];
    let of = |agent: Agent| ordered(available.iter().filter(|c| c.agent == agent), &prefer);
    let needs = |which: &str| Err(no(format!("model \"{m}\" requires a {which} agent config, but this project/profile has no {which} config")));

    if models::is_codex_alias(m) {
        let codex = of(Agent::Codex);
        if codex.is_empty() {
            return needs("Codex");
        }
        let (cfg, found) = offers.alias(&codex, m).await?;
        return Ok(pick(cfg, found));
    }
    let of_base = async |offers: &mut Offers<'_>| match base.filter(|b| b.agent == Agent::Acp) {
        Some(base) => offers.find(base, m).await.map(|found| pick(base, found)),
        None => None,
    };
    if models::is_codex(m) {
        if let Some(found) = of_base(&mut offers).await {
            return Ok(found);
        }
        let codex = of(Agent::Codex);
        if codex.len() > 1
            && let Some((cfg, found)) = offers.first(&codex, m).await
        {
            return Ok(pick(cfg, found));
        }
        if let Some(first) = codex.first() {
            return Ok(pick(first, m.into()));
        }
        if let Some((cfg, found)) = offers.first(&of(Agent::Acp), m).await {
            return Ok(pick(cfg, found));
        }
        return match base.filter(|b| has_own_api(b)) {
            Some(base) => Ok(pick(base, m.into())),
            None => needs("Codex"),
        };
    }
    if models::is_claude(m) {
        if available.is_empty() {
            return Ok(Picked::model(Some(m.into())));
        }
        if let Some(found) = of_base(&mut offers).await {
            return Ok(found);
        }
        if let Some(claude) = of(Agent::Claude).first() {
            return Ok(pick(claude, m.into()));
        }
        return match offers.first(&of(Agent::Acp), m).await {
            Some((cfg, found)) => Ok(pick(cfg, found)),
            None => needs("Claude"),
        };
    }
    // Any other: whoever has it, besides Claude Code.
    let others = ordered(available.iter().filter(|c| c.agent != Agent::Claude), &prefer);
    if let Some((cfg, found)) = offers.first(&others, m).await {
        return Ok(pick(cfg, found));
    }
    Ok(base.filter(|_| reset).map_or_else(|| Picked::model(Some(m.into())), |base| pick(base, m.into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::board;

    fn config(id: &str, agent: Agent) -> AgentConfig {
        AgentConfig { id: id.into(), name: format!("My {id}"), agent, ..AgentConfig::default() }
    }
    fn both() -> Vec<AgentConfig> {
        vec![config("claude1", Agent::Claude), config("codex1", Agent::Codex)]
    }

    #[tokio::test]
    async fn a_model_picks_the_config_that_runs_it() {
        let board = board().await;
        let new = Target { available: both(), caller_config: None, existing: None };
        let of = async |config, model| resolve(&board, &new, config, model).await;
        let picked = |config: &str, model: &str| Picked { config: Some(config.into()), model: Some(Some(model.into())) };
        assert_eq!(of(None, None).await, Ok(Picked::default()));
        assert_eq!(of(None, Some("opus")).await, Ok(picked("claude1", "opus")));
        assert_eq!(of(None, Some("gpt-6.3-astra")).await, Ok(picked("codex1", "gpt-6.3-astra")));
        assert_eq!(of(Some("codex"), None).await, Ok(Picked { config: Some("codex1".into()), model: None }));
        assert_eq!(of(Some("my claude1"), Some("sonnet")).await, Ok(picked("claude1", "sonnet")));
        let wrong = of(Some("claude1"), Some("gpt-6.3")).await.unwrap_err().message;
        assert_eq!(wrong, "model \"gpt-6.3\" is a Codex model and can't run on Claude config \"My claude1\"");
        assert!(of(Some("nobody"), None).await.unwrap_err().message.ends_with("(available: My claude1 (claude, claude1), My codex1 (codex, codex1))"));
        let alone = Target { available: vec![config("claude1", Agent::Claude)], caller_config: None, existing: None };
        assert!(resolve(&board, &alone, None, Some("astra")).await.unwrap_err().message.contains("requires a Codex agent config"));
    }

    #[tokio::test]
    async fn a_task_that_has_started_keeps_its_config() {
        let board = board().await;
        let task = Task { key: "HE-1".into(), claude_config_id: Some("claude1".into()), model: Some("opus".into()), ..Task::default() };
        let existing = |can_switch| Existing { task: &task, config: Some(config("claude1", Agent::Claude)), can_switch };
        let at = |can_switch| Target { available: both(), caller_config: None, existing: Some(existing(can_switch)) };
        assert_eq!(resolve(&board, &at(false), None, Some("haiku")).await, Ok(Picked::model(Some("haiku".into()))));
        let why = resolve(&board, &at(false), None, Some("gpt-6")).await.unwrap_err().message;
        assert_eq!(why, "can't set model \"gpt-6\" on HE-1: its agent has already started on claude (\"My claude1\")");
        assert!(resolve(&board, &at(false), Some("codex"), None).await.is_err());
        // Another agent's model isn't kept when it switches.
        let switched = resolve(&board, &at(true), Some("codex"), None).await.unwrap();
        assert_eq!(switched, Picked { config: Some("codex1".into()), model: Some(None) });
        assert_eq!(resolve(&board, &at(true), Some(""), None).await.unwrap(), Picked { config: Some("claude1".into()), model: None });
    }
}
