//! `agentTools/files.test.ts`' cases, on real folders.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use super::*;
use crate::agent_tools::task_skills::claude_skills;

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\nUse {name}.\n")
}

fn write(path: &str, content: &str) {
    fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn temp() -> (tempfile::TempDir, String) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().display().to_string();
    (d, p)
}

#[test]
fn finds_the_skills_in_a_repository() {
    let (_d, root) = temp();
    write(
        &format!("{root}/skills/alpha/SKILL.md"),
        &skill_md("alpha", "A"),
    );
    write(
        &format!("{root}/skills/alpha/nested/SKILL.md"),
        &skill_md("inside-alpha", "Belongs to alpha"),
    );
    write(
        &format!("{root}/skills/beta/SKILL.md"),
        &skill_md("beta", "B"),
    );
    write(
        &format!("{root}/.claude/skills/alpha/SKILL.md"),
        &skill_md("alpha", "A again"),
    );
    write(
        &format!("{root}/.claude/skills/gamma/SKILL.md"),
        &skill_md("gamma", "G"),
    );
    write(&format!("{root}/skills/bad/SKILL.md"), "no frontmatter");
    write(
        &format!("{root}/skills/Upper/SKILL.md"),
        &skill_md("Upper Case", "x"),
    );
    write(
        &format!("{root}/node_modules/pkg/SKILL.md"),
        &skill_md("from-node-modules", "x"),
    );
    write(
        &format!("{root}/.git/hooks/SKILL.md"),
        &skill_md("from-git", "x"),
    );
    write(
        &format!("{root}/.hidden/SKILL.md"),
        &skill_md("from-hidden", "x"),
    );
    let (found, notes) = discover(&root, None).unwrap();
    assert_eq!(
        found
            .iter()
            .map(|f| (f.path.as_str(), f.name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("skills/alpha", "alpha"),
            ("skills/beta", "beta"),
            (".claude/skills/gamma", "gamma")
        ]
    );
    assert_eq!(found[0].content, skill_md("alpha", "A"));
    assert!(
        notes.iter().any(|n| n.starts_with("skills/bad:")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|n| n.starts_with("skills/Upper:")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|n| n.starts_with(".claude/skills/alpha:")
            && n.contains("another skill is named alpha")),
        "{notes:?}"
    );
    assert_eq!(notes.len(), 3);

    let (_s, single) = temp();
    write(
        &format!("{single}/SKILL.md"),
        &skill_md("ste-writer", "Writes in STE"),
    );
    write(&format!("{single}/scripts/lint.py"), "print('lint')\n");
    let (found, notes) = discover(&single, None).unwrap();
    assert_eq!(
        found
            .iter()
            .map(|f| (f.path.as_str(), f.name.as_str()))
            .collect::<Vec<_>>(),
        [("", "ste-writer")]
    );
    assert!(notes.is_empty());

    let (_l, linked) = temp();
    fs::create_dir(format!("{linked}/s")).unwrap();
    write(
        &format!("{linked}/elsewhere/SKILL.md"),
        &skill_md("linked", "x"),
    );
    symlink(
        format!("{linked}/elsewhere/SKILL.md"),
        format!("{linked}/s/SKILL.md"),
    )
    .unwrap();
    symlink(format!("{linked}/elsewhere"), format!("{linked}/dir-link")).unwrap();
    assert_eq!(
        discover(&linked, None)
            .unwrap()
            .0
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["elsewhere"]
    );
    assert!(discover(&linked, Some("dir-link")).is_err());
}

fn mode(p: &str) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn copies_a_skills_folder_and_keeps_to_it() {
    let (_d, root) = temp();
    let from = format!("{root}/from");
    let to = format!("{root}/to");
    write(&format!("{from}/SKILL.md"), "skill");
    write(&format!("{from}/scripts/run.sh"), "#!/bin/sh\n");
    write(&format!("{from}/.git/config"), "secret");
    symlink("/etc/hostname", format!("{from}/link")).unwrap();
    symlink("/etc", format!("{from}/linked-dir")).unwrap();
    write(&format!("{to}/gone.txt"), "x");
    write(&format!("{to}/scripts"), "was a file");
    copy_skill(&from, &to);
    assert_eq!(
        fs::read_to_string(format!("{to}/SKILL.md")).unwrap(),
        "skill"
    );
    assert_eq!(
        fs::read_to_string(format!("{to}/scripts/run.sh")).unwrap(),
        "#!/bin/sh\n"
    );
    for gone in ["gone.txt", ".git", "link", "linked-dir"] {
        assert!(
            fs::symlink_metadata(format!("{to}/{gone}")).is_err(),
            "{gone}"
        );
    }
    // Files that are right aren't rewritten.
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800);
    let f = fs::File::options()
        .write(true)
        .open(format!("{to}/SKILL.md"))
        .unwrap();
    f.set_modified(old).unwrap();
    drop(f);
    copy_skill(&from, &to);
    assert_eq!(
        fs::metadata(format!("{to}/SKILL.md"))
            .unwrap()
            .modified()
            .unwrap(),
        old
    );
    write(&format!("{from}/SKILL.md"), "skill 2");
    copy_skill(&from, &to);
    assert_eq!(
        fs::read_to_string(format!("{to}/SKILL.md")).unwrap(),
        "skill 2"
    );
    let chmod = |p: &str, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    chmod(&format!("{from}/scripts/run.sh"), 0o644);
    copy_skill(&from, &to);
    assert_eq!(mode(&format!("{to}/scripts/run.sh")), 0o644);
    chmod(&format!("{from}/scripts/run.sh"), 0o755);
    copy_skill(&from, &to);
    assert_eq!(mode(&format!("{to}/scripts/run.sh")), 0o755);
}

#[test]
fn lists_a_claude_tasks_skills() {
    let (_d, root) = temp();
    let config = format!("{root}/config");
    let repo = format!("{root}/repo");
    let skill = |dir: &str, name: &str, description: &str, extra: &str| {
        write(
            &format!("{dir}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: {description}\n{extra}---\n"),
        )
    };
    let personal = format!("{config}/skills");
    let project = format!("{repo}/.claude/skills");
    skill(&format!("{personal}/mine"), "mine", "My own", "");
    skill(
        &format!("{project}/repo-skill"),
        "repo-skill",
        "From the repository",
        "",
    );
    skill(
        &format!("{project}/user-only"),
        "user-only",
        "User only",
        "disable-model-invocation: true\n",
    );
    skill(
        &format!("{project}/hidden"),
        "hidden",
        "Hidden",
        "user-invocable: false\n",
    );
    skill(&format!("{project}/aaa-draft"), "deploy", "Draft", "");
    skill(&format!("{project}/deploy"), "deploy", "Deploy", "");
    skill(
        &format!("{project}/aab-hidden"),
        "deploy2",
        "Hidden draft",
        "user-invocable: false\n",
    );
    skill(&format!("{project}/deploy2"), "deploy2", "Deploy 2", "");
    skill(&format!("{personal}/x"), "review", "Personal x", "");
    skill(&format!("{project}/review"), "review", "Review", "");
    let cache = format!("{config}/plugins/cache/market");
    skill(
        &format!("{cache}/plug/1.0.0/skills/lint"),
        "lint",
        "Old lints",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/plug/2.0.0/skills/lint"),
        "lint",
        "Lints",
        "",
    );
    skill(
        &format!("{cache}/upgraded/1.0.0/skills/review"),
        "review",
        "Old review",
        "",
    );
    skill(
        &format!("{cache}/upgraded/2.0.0/skills/review"),
        "review",
        "Review",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/upgraded/1.0.0/skills/fixed"),
        "fixed",
        "Old fixed",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/upgraded/2.0.0/skills/fixed"),
        "fixed",
        "Fixed",
        "",
    );
    let main = format!("{root}/main");
    let install =
        |v: &str| serde_json::json!([{"scope": "user", "installPath": format!("{cache}/{v}")}]);
    let scoped = serde_json::json!([
        {"scope": "project", "projectPath": main, "installPath": format!("{cache}/scoped/2.0.0")},
        {"scope": "project", "projectPath": format!("{root}/elsewhere"), "installPath": format!("{cache}/scoped/1.0.0")},
        {"scope": "user", "installPath": format!("{cache}/scoped/0.9.0")},
    ]);
    let installed = serde_json::json!({
        "version": 2,
        "plugins": {"plug@market": install("plug/2.0.0"), "upgraded@market": install("upgraded/2.0.0"), "scoped@market": scoped},
    });
    write(
        &format!("{config}/plugins/installed_plugins.json"),
        &installed.to_string(),
    );
    skill(
        &format!("{project}/source"),
        "alias-hidden",
        "Hidden",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/plug/2.0.0/skills/source-qualified"),
        "plug:alias-qualified",
        "Hidden",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/plug/2.0.0/skills/psrc"),
        "alias-plugin",
        "Hidden",
        "user-invocable: no\n",
    );
    skill(
        &format!("{cache}/scoped/0.9.0/skills/review"),
        "review",
        "User's",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/scoped/1.0.0/skills/review"),
        "review",
        "Elsewhere",
        "user-invocable: false\n",
    );
    skill(
        &format!("{cache}/scoped/2.0.0/skills/review"),
        "review",
        "Here",
        "",
    );
    skill(
        &format!("{cache}/scoped/1.0.0/skills/hidden"),
        "hidden",
        "Elsewhere",
        "",
    );
    skill(
        &format!("{cache}/scoped/2.0.0/skills/hidden"),
        "hidden",
        "Here",
        "user-invocable: false\n",
    );
    skill(&format!("{personal}/synced/bucket/pdf"), "pdf", "PDFs", "");
    fs::create_dir_all(format!("{personal}/not-a-skill")).unwrap();
    let last_run: Vec<String> = [
        "code-review",
        "anthropic-skills:pdf",
        "plug:lint",
        "upgraded:review",
        "upgraded:fixed",
        "hidden",
        "user-only",
        "deploy",
        "alias-hidden",
        "plug:alias-qualified",
        "plug:alias-plugin",
        "scoped:review",
        "scoped:hidden",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let got: Vec<(String, String)> =
        claude_skills(&config, std::slice::from_ref(&repo), Some(&main), &last_run)
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect();
    let want: Vec<(String, String)> = [
        ("aaa-draft", "Draft"),
        ("anthropic-skills:pdf", "PDFs"),
        ("code-review", ""),
        ("deploy", "Deploy"),
        ("deploy2", "Deploy 2"),
        ("mine", "My own"),
        ("plug:lint", "Lints"),
        ("repo-skill", "From the repository"),
        ("review", "Review"),
        ("scoped:review", "Here"),
        ("upgraded:fixed", "Fixed"),
        ("user-only", "User only"),
        ("x", "Personal x"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect();
    assert_eq!(got, want);
    let none: Vec<(String, String)> = claude_skills(&config, &[], None, &[])
        .into_iter()
        .map(|s| (s.name, s.description))
        .collect();
    assert_eq!(
        none,
        [
            ("mine".to_owned(), "My own".to_owned()),
            ("x".to_owned(), "Personal x".to_owned())
        ]
    );
}
