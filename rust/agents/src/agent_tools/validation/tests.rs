//! `agentTools/validation.test.ts`' cases.

use serde_json::json;

use super::*;
use crate::claude::access::tool_prefix;

fn invocable(v: &str) -> Option<bool> {
    frontmatter(&format!("---\nname: x\nuser-invocable: {v}\n---\n")).map(|f| f.user_invocable)
}

fn long(n: usize) -> String {
    format!("---\nname: ok\ndescription: {}\n---\n", "é".repeat(n))
}

#[test]
fn reads_a_skills_frontmatter() {
    assert_eq!(
        frontmatter(
            "---\nname: deploy\ndescription: \"Deploy the app\"\nallowed-tools: Bash\n---\n\nBody\n"
        ),
        Some(Frontmatter {
            name: "deploy".into(),
            description: "Deploy the app".into(),
            user_invocable: true
        })
    );
    assert_eq!(
        frontmatter(
            "---\nname: 'x'\ndescription: >\n  Folded\n  text\nother: 1\nuser-invocable: false\n---\n"
        ),
        Some(Frontmatter {
            name: "x".into(),
            description: "Folded text".into(),
            user_invocable: false
        })
    );
    for v in [
        "true",
        "TRUE",
        "Yes",
        "on",
        "1",
        "true # x",
        "\"true\"",
        "'yes' # x",
    ] {
        assert_eq!(invocable(v), Some(true), "{v}");
    }
    for v in [
        "false",
        "FALSE",
        "no",
        "off",
        "0",
        "false # Only the model",
        "'false'",
        "\"true # x\"",
        "",
        "# x",
        "maybe",
        "true maybe",
    ] {
        assert_eq!(invocable(v), Some(false), "{v}");
    }
    assert!(frontmatter("---\nname: x\n---\n").unwrap().user_invocable);
    assert_eq!(frontmatter("no frontmatter"), None);
    assert_eq!(frontmatter("---\nname: unterminated\n"), None);
}

#[test]
fn checks_skills_and_the_names_of_others_skills_to_turn_off() {
    assert!(check_skill("---\nname: ok-1\ndescription: d\n---\n").is_ok());
    assert!(check_skill("---\nname: Bad Name\ndescription: d\n---\n").is_err());
    assert!(check_skill("---\nname: ok\n---\n").is_err());
    assert!(check_skill("# just markdown").is_err());
    assert!(check_skill(&long(MAX_DESCRIPTION)).is_ok());
    assert!(check_skill(&long(MAX_DESCRIPTION + 1)).is_err());
    assert!(
        valid_other_skill("pdf")
            && valid_other_skill("my-plugin:do_it")
            && valid_other_skill("Legacy.Command")
    );
    assert!(
        !(valid_other_skill("two words")
            || valid_other_skill("x)")
            || valid_other_skill("a,b")
            || valid_other_skill(""))
    );
}

#[test]
fn lets_saved_bad_skill_names_through() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let saved = s(&["old one", "other bad", "pdf"]);
    assert_eq!(
        check_disabled_skills(&saved, s(&["docx", "old one", "other bad", "pdf"])).unwrap(),
        s(&["docx", "old one", "other bad", "pdf"])
    );
    assert_eq!(
        check_disabled_skills(&saved, s(&["other bad"])).unwrap(),
        s(&["other bad"])
    );
    assert!(check_disabled_skills(&saved, s(&["new bad", "pdf"])).is_err());
}

#[test]
fn checks_servers_configs_and_names() {
    use huntaway_protocol::contracts::McpServerConfigType as T;
    assert_eq!(
        check_server_config(&json!({"url": "https://x"}))
            .unwrap()
            .r#type,
        Some(T::Http)
    );
    assert_eq!(
        check_server_config(&json!({"command": "npx", "args": ["-y", "pkg"]}))
            .unwrap()
            .r#type,
        Some(T::Stdio)
    );
    assert_eq!(
        check_server_config(&json!({"command": "x", "timeout": 5}))
            .unwrap()
            .rest["timeout"],
        json!(5)
    );
    assert!(check_server_config(&json!({"type": "stdio"})).is_err());
    assert!(check_server_config(&json!({"command": "x", "args": "-y"})).is_err());
    assert!(check_server_config(&json!({"url": "https://x", "headers": {"a": 1}})).is_err());
    assert!(check_server_config(&json!({"type": "ws", "url": "x"})).is_err());
    assert!(check_server_config(&json!("x")).is_err());
    assert!(check_server_name("huntaway").is_err());
    assert!(check_server_name("has space").is_err());
    assert!(check_server_name("my-server_2").is_ok());
}

#[test]
fn names_servers_tools_like_claude_code() {
    assert_eq!(
        tool_prefix("claude.ai Google Drive"),
        "mcp__claude_ai_Google_Drive"
    );
    assert_eq!(tool_prefix("my-server_2"), "mcp__my-server_2");
}

#[test]
fn normalizes_what_to_clone() {
    assert_eq!(
        normalize_url("danyuchn/asd-ste100-skill").unwrap(),
        "https://github.com/danyuchn/asd-ste100-skill"
    );
    assert_eq!(
        normalize_url(" owner/repo.git ").unwrap(),
        "https://github.com/owner/repo"
    );
    assert_eq!(
        normalize_url("https://github.com/o/r").unwrap(),
        "https://github.com/o/r"
    );
    assert_eq!(
        normalize_url("git@github.com:o/r.git").unwrap(),
        "git@github.com:o/r.git"
    );
    assert_eq!(
        normalize_url("ssh://git@host/o/r").unwrap(),
        "ssh://git@host/o/r"
    );
    assert_eq!(normalize_url("/srv/repo").unwrap(), "/srv/repo");
    for bad in [
        "",
        "  ",
        "--upload-pack=x",
        "-c",
        "ext::sh -c id",
        "ext::sh%20-c%20id",
        "fd::3",
        "ftp://x/y",
        "a/b/c",
        "../x",
        "owner",
        "https://x y",
        "a/b\nc",
        "./rel/path",
    ] {
        assert!(normalize_url(bad).is_err(), "[{bad}]");
    }
    assert_eq!(check_ref(None).unwrap(), None);
    assert_eq!(check_ref(Some("  ")).unwrap(), None);
    assert_eq!(
        check_ref(Some("v1.2/x")).unwrap().as_deref(),
        Some("v1.2/x")
    );
    for bad in ["--foo", "a b", "a..b", "/x", "a;b"] {
        assert!(check_ref(Some(bad)).is_err(), "{bad}");
    }
    assert_eq!(
        source_name("https://github.com/o/my-skills.git"),
        "my-skills"
    );
    assert_eq!(source_name("git@host:o/r"), "r");
    assert_eq!(source_name("/srv/repos/skills/"), "skills");
}

#[test]
fn checks_a_sources_subfolder() {
    assert_eq!(
        check_subdir(Some(" /skills/en/ ")).unwrap().as_deref(),
        Some("skills/en")
    );
    assert_eq!(
        check_subdir(Some("./skills//en")).unwrap().as_deref(),
        Some("skills/en")
    );
    assert_eq!(check_subdir(Some("")).unwrap(), None);
    assert_eq!(check_subdir(None).unwrap(), None);
    for bad in ["../x", "skills/../..", ".git", "a\\b", "a\u{0}b"] {
        assert!(check_subdir(Some(bad)).is_err(), "{bad}");
    }
}

#[test]
fn passes_the_skills_this_repository_ships() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let mut names = vec![];
    for e in std::fs::read_dir(&root).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            names.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    assert!(names.contains(&"learning-guide".to_owned()));
    assert!(names.contains(&"learning-quiz".to_owned()));
    for name in names {
        let text = std::fs::read_to_string(root.join(&name).join("SKILL.md")).unwrap();
        assert_eq!(check_skill(&text).unwrap().name, name);
    }
}
