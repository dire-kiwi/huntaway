//! `agentTools/effective.test.ts`' cases.

use huntaway_protocol::contracts::{McpServer, McpServerConfig, SeenSkill, TaskSkill};
use indexmap::IndexMap;
use serde_json::json;

use super::*;

const PROJECT: &str = "a";

fn skill(name: &str, owner: Option<&str>, enabled: bool, content: Option<&str>) -> SkillRow {
    SkillRow {
        id: format!("{}-{name}", owner.unwrap_or("g")),
        project_id: owner.map(str::to_owned),
        name: name.into(),
        description: format!("{name} (board)"),
        content: content
            .map(str::to_owned)
            .unwrap_or_else(|| format!("---\nname: {name}\ndescription: d\n---\n")),
        enabled,
        source_id: None,
        source_path: None,
        builtin: false,
        dir: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

fn on(name: &str, owner: Option<&str>) -> SkillRow {
    skill(name, owner, true, None)
}

fn server(name: &str, owner: Option<&str>) -> McpServer {
    McpServer {
        id: format!("{}-{name}", owner.unwrap_or("g")),
        project_id: owner.map(str::to_owned),
        name: name.into(),
        config: serde_json::from_value::<McpServerConfig>(
            json!({"type": "http", "url": "https://x"}),
        )
        .unwrap(),
        enabled: true,
        auto_allow: false,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

fn inventory() -> Inventory {
    Inventory {
        project: true,
        ..Inventory::default()
    }
}

fn switches(v: &[(&str, bool)]) -> IndexMap<String, bool> {
    v.iter().map(|(k, b)| (k.to_string(), *b)).collect()
}

fn names(v: &[SkillRow]) -> Vec<&str> {
    v.iter().map(|s| s.name.as_str()).collect()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn with_front(name: &str, extra: &str) -> SkillRow {
    skill(
        name,
        Some(PROJECT),
        true,
        Some(&format!("---\nname: {name}\ndescription: d\n{extra}---\n")),
    )
}

fn found(names: &[&str]) -> Vec<TaskSkill> {
    names
        .iter()
        .map(|n| TaskSkill {
            name: n.to_string(),
            description: String::new(),
        })
        .collect()
}

#[test]
fn adds_the_boards_skills_a_user_can_call() {
    let board = vec![
        with_front("deploy", ""),
        with_front("hidden", "user-invocable: false # Only the model\n"),
        with_front("no", "user-invocable: No\n"),
        with_front("user-only", "disable-model-invocation: true\n"),
    ];
    let got = with_board_skills(
        &found(&["zeta", "hidden", "deploy"]),
        &board,
        false,
        &s(&["zeta"]),
    );
    assert_eq!(
        got[0],
        TaskSkill {
            name: "deploy".into(),
            description: "deploy (board)".into()
        }
    );
    assert_eq!(
        got.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["deploy", "user-only"]
    );
    assert_eq!(
        with_board_skills(&[], &board, true, &[])
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["deploy", "hidden", "no", "user-only"]
    );
}

#[test]
fn follows_the_profile_unless_the_project_overrides() {
    let on_ = on("on", None);
    let off = on("off", None);
    let own = on("own", Some(PROJECT));
    let inv = Inventory {
        own_skills: vec![own.clone()],
        global_skills: vec![on_.clone(), off.clone()],
        profile_switches: switches(&[(&on_.id, true)]),
        ..inventory()
    };
    assert_eq!(names(&effective(&inv, &[]).skills), ["own", "on"]);
    let over = Inventory {
        project_switches: switches(&[(&on_.id, false), (&off.id, true)]),
        ..inv.clone()
    };
    assert_eq!(names(&effective(&over, &[]).skills), ["own", "off"]);
    let mine = on("on", Some(PROJECT));
    let both = Inventory {
        own_skills: vec![own.clone(), mine.clone()],
        ..inv.clone()
    };
    assert_eq!(
        effective(&both, &[])
            .skills
            .iter()
            .map(|s| s.project_id.as_deref())
            .collect::<Vec<_>>(),
        [Some(PROJECT), Some(PROJECT)]
    );
    let mine_off = SkillRow {
        enabled: false,
        ..mine
    };
    let switched = Inventory {
        own_skills: vec![own, mine_off],
        ..inv
    };
    assert_eq!(
        effective(&switched, &[])
            .skills
            .iter()
            .map(|s| s.project_id.as_deref())
            .collect::<Vec<_>>(),
        [Some(PROJECT), None]
    );
}

#[test]
fn gives_a_thread_board_skills_the_project_doesnt_have_on() {
    let inv = Inventory {
        own_skills: vec![
            on("own", Some(PROJECT)),
            skill("local-off", Some(PROJECT), false, None),
            on("dup", Some(PROJECT)),
        ],
        global_skills: vec![
            on("global", None),
            skill("dead", None, false, None),
            on("dup", None),
        ],
        ..inventory()
    };
    assert_eq!(names(&effective(&inv, &[]).skills), ["own", "dup"]);
    let got = effective(
        &inv,
        &s(&["global", "dead", "missing", "dup", "own", "local-off"]),
    )
    .skills;
    assert_eq!(names(&got), ["own", "dup", "global", "local-off"]);
    assert_eq!(got[1].project_id.as_deref(), Some(PROJECT));
    let own_audit = skill("thread-audit", Some(PROJECT), false, None);
    let global_audit = on("thread-audit", None);
    let both = Inventory {
        own_skills: vec![own_audit.clone()],
        global_skills: vec![global_audit.clone()],
        project_switches: switches(&[(&global_audit.id, true)]),
        ..inventory()
    };
    assert_eq!(effective(&both, &[]).skills[0].id, global_audit.id);
    assert_eq!(
        effective(&both, &s(&["thread-audit"])).skills[0].id,
        own_audit.id
    );
}

#[test]
fn keeps_the_google_server_from_a_projects_runs() {
    let google = server("google", None);
    let other = server("other", None);
    let inv = Inventory {
        global_servers: vec![google.clone(), other.clone()],
        profile_switches: switches(&[(&google.id, true), (&other.id, true)]),
        ..inventory()
    };
    let names = |inv: &Inventory| {
        effective(inv, &[])
            .servers
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&inv), ["other"]);
    assert_eq!(
        names(&Inventory {
            project: false,
            ..inv
        }),
        ["google", "other"]
    );
}

#[test]
fn records_what_runs_had() {
    let now = "2026-11-12T10:00:00.000Z";
    let cutoff = "2026-10-29T10:00:00.000Z";
    let init = InitTools {
        skills: Some(json!(["zeta", "alpha"])),
        mcp_servers: Some(json!([
            {"name": "huntaway", "status": "connected"},
            {"name": "claude.ai Gmail", "status": "needs-auth", "source": "claudeai"},
        ])),
    };
    let mut seen = merge_seen(None, &init, &s(&["alpha"]), now, cutoff);
    let skill_names = |s: &SeenTools| s.skills.iter().map(|v| v.name.clone()).collect::<Vec<_>>();
    assert_eq!(skill_names(&seen), ["alpha", "zeta"]);
    assert_eq!(
        serde_json::to_value(&seen.mcp_servers).unwrap(),
        json!([{"name": "claude.ai Gmail", "status": "needs-auth", "source": "claudeai", "at": now}])
    );
    assert_eq!(seen.board_skills, Some(s(&["alpha"])));
    let later = "2026-11-12T11:00:00.000Z";
    seen = merge_seen(
        Some(&seen),
        &InitTools {
            skills: Some(json!(["beta"])),
            mcp_servers: Some(json!([])),
        },
        &[],
        later,
        cutoff,
    );
    assert_eq!(skill_names(&seen), ["alpha", "beta", "zeta"]);
    assert_eq!(seen.mcp_servers[0].name.as_deref(), Some("claude.ai Gmail"));
    seen = SeenTools {
        skills: seen
            .skills
            .iter()
            .map(|v| {
                if v.name == "alpha" {
                    SeenSkill {
                        name: v.name.clone(),
                        at: "2000-01-01T00:00:00.000Z".into(),
                    }
                } else {
                    v.clone()
                }
            })
            .collect(),
        mcp_servers: seen.mcp_servers.clone(),
        board_skills: None,
        at: seen.at.clone(),
    };
    seen = merge_seen(
        Some(&seen),
        &InitTools {
            skills: Some(json!(["beta"])),
            mcp_servers: None,
        },
        &[],
        later,
        cutoff,
    );
    assert_eq!(skill_names(&seen), ["beta", "zeta"]);
    assert_eq!(last_run_skills(Some(&seen)), ["beta"]);
    assert!(last_run_skills(None).is_empty());
}
