//! HA-185: a service's or the desktop app's settings for `huntaway serve` must not reach a server the agent starts
//! (Shim.test.ts's "an agent's run doesn't get the server's own settings"). A test binary of its own, as it sets this
//! process's environment.

mod common;

use common::{Options, TestRuns};
use huntaway_platform::config::{SERVE_ENV, ServerConfig};
use huntaway_runs::RunKind;
use huntaway_runs::shim::ProcessSpec;
use huntaway_store::datadir::run::Launch;

#[tokio::test]
async fn an_agent_s_run_doesn_t_get_the_server_s_own_settings() {
    let stand_in = tempfile::tempdir().unwrap();
    // A stand-in ia-shim (`ia-shim <run dir> -- <program> <args>`) that writes down the environment it was started with.
    let shim = stand_in.path().join("shim");
    std::fs::write(
        &shim,
        "#!/bin/sh\nenv > \"$1/env.txt\"\necho $$ > \"$1/pid\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: this binary's only test, before it starts anything that reads the environment.
    unsafe {
        std::env::set_var("HA185_KEPT", "yes");
        std::env::set_var("HUNTAWAY_CLAUDE_BIN", "/bin/true");
        for k in SERVE_ENV {
            std::env::set_var(k, format!("from-the-server-{k}"));
        }
    }
    let agent_env = ServerConfig::test(stand_in.path()).agent_env();
    let t = TestRuns::with(Options {
        shim_bin: Some(shim),
        agent_env,
    });
    let task = t.fake_task();
    let run = t.new_run(&task, RunKind::Prompt);
    let cwd = t.tmp.path().to_string_lossy().into_owned();
    t.dir
        .prepare(
            &run.id,
            &Launch {
                cwd: cwd.clone(),
                ..Launch::default()
            },
        )
        .unwrap();
    let spec = ProcessSpec {
        program: "true".into(),
        args: vec![],
        env: vec![("HUNTAWAY_FROM_LAUNCH".into(), "1".into())],
        cwd,
    };
    t.shim.spawn(&run.id, &spec).await.unwrap();
    let env = std::fs::read_to_string(t.dir.path(&run.id).join("env.txt")).unwrap();
    let vars: std::collections::HashMap<&str, &str> =
        env.lines().filter_map(|l| l.split_once('=')).collect();
    for k in SERVE_ENV {
        assert!(!vars.contains_key(k), "{k} reached the agent");
    }
    assert_eq!(vars.get("HA185_KEPT"), Some(&"yes"));
    assert_eq!(vars.get("HUNTAWAY_CLAUDE_BIN"), Some(&"/bin/true"));
    assert_eq!(vars.get("HUNTAWAY_FROM_LAUNCH"), Some(&"1"));
    assert!(!vars.get("PATH").unwrap_or(&"").is_empty());
}
