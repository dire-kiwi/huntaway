//! What a profile is set to, in words, and who reviews its tasks (apps/web/src/components/settings/hosts and
//! task/Reviewers.tsx).

use crate::logic::badges::plural;
use crate::model::{Config, Host, Profile, Reviewer};

/// How many reviewers a task can have.
pub const MOST_REVIEWERS: usize = 6;

/// The styles Claude Code comes with, and what each does.
pub const STYLES: [(&str, &str); 5] = [
    ("default", "Claude Code's own: completes coding tasks efficiently"),
    ("Proactive", "Claude executes immediately, minimizes interruptions, and prefers action over planning"),
    ("Concise", "Claude responds tersely, leading with results and skipping preamble and narration"),
    ("Explanatory", "Claude explains its implementation choices and codebase patterns"),
    ("Learning", "Claude pauses and asks you to write small pieces of code for hands-on practice"),
];

/// Where the repositories of the profile called `name` are cloned to unless it says so.
pub fn clone_dir(name: &str) -> String {
    let name = name.trim().replace('/', "-");
    if matches!(name.as_str(), "" | "." | "..") { "~".into() } else { format!("~/{name}") }
}

/// The logins a profile has, in its order.
pub fn configs_of<'a>(configs: &'a [Config], p: &Profile) -> Vec<&'a Config> {
    p.claude_config_ids.iter().filter_map(|id| configs.iter().find(|c| c.host_id == p.host_id && c.id == *id)).collect()
}

pub fn configs_said(configs: &[Config], p: &Profile) -> String {
    let names: Vec<&str> = configs_of(configs, p).iter().map(|c| c.name.as_str()).collect();
    if names.is_empty() { "Claude's default config".into() } else { names.join(", ") }
}

/// What a profile is set to, on one line.
pub fn about(configs: &[Config], hosts: &[Host], p: &Profile) -> String {
    let host = |id: &str| hosts.iter().find(|h| h.id == id).map_or_else(|| "?".to_owned(), |h| h.name.clone());
    let asana = if p.asana_enabled == Some(false) { Some("Asana off".to_owned()) } else { p.asana_user.as_ref().map(|u| format!("Asana: {u}")) };
    let who = if p.agent_access.iter().any(|a| a == "*") { "every profile".to_owned() } else { p.agent_access.join(", ") };
    let all = [
        Some(configs_said(configs, p)),
        p.default_model.clone(),
        p.github_account.as_ref().map(|a| format!("GitHub: {a}")),
        p.clone_dir.as_ref().map(|d| format!("clones into {d}")),
        asana,
        p.assistant_host.as_ref().map(|h| format!("assistant on {}", host(h))),
        (!who.is_empty()).then(|| format!("agents from {who} can use it")),
    ];
    all.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The skills named in what someone wrote: without the sign a command starts with, each once.
pub fn parse_skills(said: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for one in said.split(|c: char| c.is_whitespace() || c == ',') {
        let one = one.trim_start_matches(['/', '$']);
        if !one.is_empty() && !all.iter().any(|a| a == one) {
            all.push(one.to_owned());
        }
    }
    all
}

/// Who a reviewer is, on one line.
pub fn reviewer_said(r: &Reviewer, configs: &[&Config]) -> String {
    let config = r
        .claude_config_id
        .as_ref()
        .map_or("The task's config", |id| configs.iter().find(|c| c.id == *id).map_or("Deleted config (uses the task's)", |c| c.name.as_str()));
    let skills = r.skills.as_ref().map_or(0, Vec::len);
    let all = [
        Some(config.to_owned()),
        Some(r.model.clone().unwrap_or_else(|| "default model".into())),
        Some(r.effort.as_ref().map_or_else(|| "default effort".into(), |e| format!("{e} effort"))),
        r.prompt.as_ref().filter(|p| !p.trim().is_empty()).map(|_| "own instructions".into()),
        (skills > 0).then(|| plural(skills, "skill")),
    ];
    all.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_profile_is_said_on_one_line() {
        let configs = vec![Config { host_id: "h".into(), id: "1".into(), name: "Main".into(), ..Config::default() }];
        let hosts = vec![Host { id: "b".into(), name: "Box".into(), ..Host::default() }];
        let mut p: Profile =
            serde_json::from_value(json!({ "host_id": "h", "id": "p", "name": "Work", "claude_config_ids": ["gone", "1"], "default_model": "opus",
            "asana_user": "Sam", "assistant_host": "b", "agent_access": ["Home", "Play"] }))
            .unwrap();
        assert_eq!(about(&configs, &hosts, &p), "Main · opus · Asana: Sam · assistant on Box · agents from Home, Play can use it");
        p = Profile { asana_enabled: Some(false), agent_access: vec!["*".into()], ..Profile::default() };
        assert_eq!(about(&configs, &hosts, &p), "Claude's default config · Asana off · agents from every profile can use it");
    }

    #[test]
    fn repositories_go_in_a_folder_of_the_profile() {
        assert_eq!([clone_dir(" a/b "), clone_dir(".."), clone_dir("")], ["~/a-b", "~", "~"]);
    }

    #[test]
    fn skills_are_read_however_they_are_written() {
        assert_eq!(parse_skills("/tldr, $changelog tldr  ,x"), ["tldr", "changelog", "x"]);
    }

    #[test]
    fn a_reviewer_is_said_and_sent_with_what_it_has() {
        let c = Config { id: "1".into(), name: "Main".into(), ..Config::default() };
        let r = Reviewer { claude_config_id: Some("1".into()), effort: Some("high".into()), skills: Some(vec!["a".into(), "b".into()]), ..Reviewer::default() };
        assert_eq!(reviewer_said(&r, &[&c]), "Main · default model · high effort · 2 skills");
        assert_eq!(serde_json::to_value(Reviewer::default()).unwrap(), json!({ "claude_config_id": null, "model": null, "effort": null }));
        assert_eq!(
            reviewer_said(&Reviewer { claude_config_id: Some("x".into()), ..Reviewer::default() }, &[]),
            "Deleted config (uses the task's) · default model · default effort"
        );
    }
}
