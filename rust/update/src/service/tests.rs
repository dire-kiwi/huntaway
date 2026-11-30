//! Service.test.ts's cases. systemctl and loginctl are a fake [`Systemd`] and the unit folder is in the test's config
//! folder: no test touches this machine's units or lingering.

use std::sync::Mutex;

use super::*;

fn spec() -> Spec {
    Spec {
        exe: "/opt/huntaway/huntaway".into(),
        args: ["serve", "--host", "127.0.0.1", "--port", "7878"]
            .map(str::to_owned)
            .to_vec(),
        env: vec![(
            "HUNTAWAY_RELEASE_UPDATES".into(),
            "dire-kiwi/huntaway".into(),
        )],
        shell: "/bin/bash".into(),
        cwd: "/home/me".into(),
        port: 7878,
    }
}

type Answer = Box<dyn Fn(&str, &[&str]) -> CtlResult + Send + Sync>;

/// A machine that answers as told and records every command.
struct Fake {
    booted: bool,
    lingering: bool,
    cgroup: Option<String>,
    answer: Option<Answer>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn new() -> Fake {
        Fake {
            booted: true,
            lingering: false,
            cgroup: None,
            answer: None,
            calls: Mutex::default(),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn reply(&self, program: &str, args: &[&str]) -> CtlResult {
        self.answer.as_ref().map_or(
            CtlResult {
                success: true,
                out: String::new(),
            },
            |a| a(program, args),
        )
    }
}

impl Systemd for Fake {
    fn booted(&self) -> bool {
        self.booted
    }
    fn systemctl(&self, args: &[&str]) -> CtlResult {
        self.calls
            .lock()
            .unwrap()
            .push(format!("systemctl --user {}", args.join(" ")));
        self.reply("systemctl", args)
    }
    fn loginctl(&self, args: &[&str]) -> CtlResult {
        self.calls
            .lock()
            .unwrap()
            .push(format!("loginctl {}", args.join(" ")));
        self.reply("loginctl", args)
    }
    fn cgroup(&self) -> Option<String> {
        self.cgroup.clone()
    }
    fn lingering(&self, _: &str) -> bool {
        self.lingering
    }
    fn hand_over(&self, unit: &str, restart: bool, pid: u32) {
        self.calls.lock().unwrap().push(format!(
            "hand over: {} {unit} after {pid}",
            if restart { "restart" } else { "start" }
        ));
    }
}

fn config(home: &Path) -> ServiceConfig {
    ServiceConfig {
        config_home: home.to_path_buf(),
        user: "me".into(),
        desktop_version: None,
    }
}

#[test]
fn unit_names_go_by_port() {
    assert_eq!(unit_name(7878), "huntaway-7878.service");
    assert_eq!(unit_name(7900), "huntaway-7900.service");
}

#[test]
fn service_of_reads_the_unit_from_the_cgroup() {
    assert_eq!(
        service_of(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/huntaway-7878.service\n"
        ),
        Some(("huntaway-7878.service".into(), true))
    );
    assert_eq!(
        service_of("0::/system.slice/huntaway.service\n"),
        Some(("huntaway.service".into(), false))
    );
    assert_eq!(
        service_of("0::/user.slice/user-1000.slice/session-254.scope\n"),
        None
    );
    assert_eq!(
        service_of("0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-foot-1.scope\n"),
        None
    );
    assert_eq!(service_of(""), None);
    assert_eq!(
        service_of(
            "12:pids:/x\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/huntaway-7900.service\n"
        ),
        Some(("huntaway-7900.service".into(), true))
    );
}

#[test]
fn kept_env_keeps_the_servers_settings_not_one_starts() {
    let env: Vec<(String, String)> = [
        ("HUNTAWAY_RELEASE_UPDATES", "o/r"),
        ("HUNTAWAY_DATA_DIR", "/d"),
        ("HUNTAWAY_RESTART_FILE", "/tmp/x/next"),
        ("HUNTAWAY_BUNDLED_SERVER", "/a"),
        ("HUNTAWAY_DESKTOP_SHELL", "1"),
        ("HUNTAWAY_SKIP_DB_BACKUP_ONCE", "1"),
        ("HUNTAWAY_EXE", "/x/huntaway"),
        ("HUNTAWAY_PLUGIN_HOST", "/x/plugin-host/src/main.js"),
        ("HUNTAWAY_NODE", "/x/node/bin/node"),
        ("PATH", "/bin"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .to_vec();
    assert_eq!(
        kept_env(&env),
        vec![
            ("HUNTAWAY_DATA_DIR".to_owned(), "/d".to_owned()),
            ("HUNTAWAY_RELEASE_UPDATES".into(), "o/r".into())
        ]
    );
}

#[test]
fn unit_text_quotes_for_systemd_and_the_shell() {
    let s = Spec {
        exe: "/home/a b/it's/huntaway".into(),
        args: [
            "serve",
            "--name",
            "my \"box\" 100%",
            "--data-dir",
            "/d/$HOME",
        ]
        .map(str::to_owned)
        .to_vec(),
        env: vec![("HUNTAWAY_TOKEN".into(), "a\"b%c$d\\e".into())],
        ..spec()
    };
    let t = unit_text(&s).unwrap();
    for line in [
        "KillMode=process",
        "WantedBy=default.target",
        "Restart=on-failure",
        "RestartSec=5",
        r#"Environment="HUNTAWAY_TOKEN=a\"b%%c$d\\e""#,
    ] {
        assert!(t.lines().any(|l| l == line), "{line} in\n{t}");
    }
    assert_eq!(
        t.lines().find(|l| l.starts_with("ExecStart=")).unwrap(),
        r#"ExecStart="/bin/bash" -lc "exec '/home/a b/it'\\''s/huntaway' 'serve' '--name' 'my \"box\" 100%%' '--data-dir' '/d/$$HOME'""#
    );
    let refused = unit_text(&Spec {
        args: vec!["serve".into(), "--name".into(), "a\nb".into()],
        ..spec()
    });
    assert!(refused.unwrap_err().contains("can't go in a unit file"));
}

#[test]
fn the_unit_runs_in_the_folder_the_server_was_started_in() {
    let t = unit_text(&Spec {
        args: vec!["serve".into(), "--data-dir".into(), "board".into()],
        cwd: "/home/me/hosts/100% a".into(),
        ..spec()
    })
    .unwrap();
    assert!(
        t.lines()
            .any(|l| l == "WorkingDirectory=-/home/me/hosts/100%% a")
    );
}

#[test]
fn install_writes_and_enables_the_unit_and_turns_lingering_on() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let mut said = vec![];
    let st = install(&config(dir.path()), &fake, &spec(), &mut |l| {
        said.push(l.to_owned())
    })
    .unwrap();
    let path = dir.path().join("systemd/user/huntaway-7878.service");
    assert_eq!(
        (st.path.as_str(), st.installed),
        (path.to_str().unwrap(), true)
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("exec '/opt/huntaway/huntaway' 'serve' '--host' '127.0.0.1' '--port' '7878'")
    );
    assert_eq!(
        fake.calls(),
        [
            "loginctl enable-linger",
            "systemctl --user daemon-reload",
            "systemctl --user enable huntaway-7878.service"
        ]
    );
    assert!(said[0].starts_with("wrote "));
}

#[test]
fn install_says_when_lingering_cant_be_turned_on_and_carries_on() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake {
        answer: Some(Box::new(|p, _| CtlResult {
            success: p != "loginctl",
            out: if p == "loginctl" {
                "Access denied".into()
            } else {
                String::new()
            },
        })),
        ..Fake::new()
    };
    let mut said = vec![];
    install(&config(dir.path()), &fake, &spec(), &mut |l| {
        said.push(l.to_owned())
    })
    .unwrap();
    assert!(
        said.iter()
            .any(|l| l.contains("Access denied") && l.contains("sudo loginctl enable-linger"))
    );
    assert!(
        fake.calls()
            .contains(&"systemctl --user enable huntaway-7878.service".to_owned())
    );
}

#[test]
fn install_fails_with_systemctls_error() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake {
        lingering: true,
        answer: Some(Box::new(|_, args| CtlResult {
            success: !args.contains(&"enable"),
            out: if args.contains(&"enable") {
                "it failed".into()
            } else {
                String::new()
            },
        })),
        ..Fake::new()
    };
    let e = install(&config(dir.path()), &fake, &spec(), &mut |_| {}).unwrap_err();
    assert_eq!(
        e,
        "systemctl --user enable huntaway-7878.service failed: it failed"
    );
}

#[test]
fn status_is_none_without_systemd_or_from_the_desktop_app() {
    let dir = tempfile::tempdir().unwrap();
    let c = config(dir.path());
    assert!(
        status_of(
            &c,
            &Fake {
                booted: false,
                ..Fake::new()
            },
            7878
        )
        .is_none()
    );
    assert!(status_of(&c, &Fake::new(), 7878).is_some());
    let desktop = ServiceConfig {
        desktop_version: Some("0.5.0".into()),
        ..c
    };
    assert!(status_of(&desktop, &Fake::new(), 7878).is_none());
}

#[test]
fn status_says_whether_the_unit_is_installed_and_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let c = config(dir.path());
    let fake = Fake::new();
    let st = status_of(&c, &fake, 7900).unwrap();
    assert_eq!(
        (st.unit.as_str(), st.installed, st.enabled, st.running),
        ("huntaway-7900.service", false, false, false)
    );
    install(
        &c,
        &fake,
        &Spec {
            port: 7900,
            ..spec()
        },
        &mut |_| {},
    )
    .unwrap();
    let wants = dir.path().join("systemd/user/default.target.wants");
    std::fs::create_dir_all(&wants).unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("systemd/user/huntaway-7900.service"),
        wants.join("huntaway-7900.service"),
    )
    .unwrap();
    let st = status_of(&c, &fake, 7900).unwrap();
    assert_eq!((st.installed, st.enabled), (true, true));
}

#[test]
fn a_server_running_as_its_unit_says_so_and_one_run_by_another_says_which() {
    let dir = tempfile::tempdir().unwrap();
    let c = config(dir.path());
    let user = Fake {
        cgroup: Some(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/huntaway-7878.service\n"
                .into(),
        ),
        ..Fake::new()
    };
    let st = status_of(&c, &user, 7878).unwrap();
    assert_eq!((st.running, st.other), (true, None));
    let system = Fake {
        cgroup: Some("0::/system.slice/other.service\n".into()),
        ..Fake::new()
    };
    assert_eq!(
        status_of(&c, &system, 7878).unwrap().other.as_deref(),
        Some("other.service (system)")
    );
}

#[test]
fn install_and_switch_needs_bin_huntaway() {
    let dir = tempfile::tempdir().unwrap();
    let server = ServerConfig::test(dir.path());
    let restarts = Restarts::new(
        Arc::new(huntaway_platform::events::Events::new()),
        crate::supervisor::Supervisor::default(),
        vec![],
    );
    let service = Service {
        config: config(dir.path()),
        systemd: Arc::new(Fake::new()),
        port: 7878,
        server,
        restarts,
    };
    let RpcError::Unavailable { reason, .. } = service.install_and_switch().unwrap_err() else {
        panic!()
    };
    assert!(reason.contains("wasn't started by bin/huntaway"));
}

fn config_of(args: &[&str], bundled: Option<&str>) -> ServerConfig {
    let mut c = ServerConfig::test("/tmp/none");
    c.args = args.iter().map(|a| (*a).to_owned()).collect();
    c.cwd = "/home/me/hosts/a".into();
    c.huntaway_env = vec![("HUNTAWAY_DATA_DIR".into(), "board".into())];
    c.bundled_server = bundled.map(str::to_owned);
    c
}

#[test]
fn this_server_runs_on_the_port_it_has() {
    let s = this_server(
        &config_of(&["serve", "--host", "127.0.0.1", "--port", "0"], None),
        "/x/huntaway",
        7900,
    );
    assert_eq!(s.args, ["serve", "--host", "127.0.0.1", "--port", "7900"]);
    assert_eq!(
        (s.port, s.cwd.as_str(), s.exe.as_str(), s.env.clone()),
        (
            7900,
            "/home/me/hosts/a",
            "/x/huntaway",
            vec![("HUNTAWAY_DATA_DIR".to_owned(), "board".to_owned())]
        )
    );
    assert!(
        unit_text(&s)
            .unwrap()
            .lines()
            .any(|l| l == "WorkingDirectory=-/home/me/hosts/a")
    );
}

#[test]
fn this_server_names_serve_for_a_server_started_without_arguments() {
    assert_eq!(
        this_server(&config_of(&[], None), "/x", 7878).args,
        ["serve", "--port", "7878"]
    );
    assert_eq!(
        this_server(&config_of(&["--port=7000"], None), "/x", 7878).args,
        ["serve", "--port", "7878"]
    );
}

#[test]
fn names_the_release_the_host_was_installed_as_not_the_one_it_updated_to() {
    assert_eq!(
        this_server(
            &config_of(&["serve"], Some("/opt/huntaway/huntaway")),
            "/data/app/0.2.0/huntaway",
            7878
        )
        .exe,
        "/opt/huntaway/huntaway"
    );
}

#[test]
fn systemd_reads_the_unit_without_complaint() {
    // systemd's own parser, where it's installed; it only reads the file.
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("100% a b");
    std::fs::create_dir_all(&cwd).unwrap();
    let file = dir.path().join("huntaway-7999.service");
    let s = Spec {
        exe: "/bin/true".into(),
        shell: "/bin/sh".into(),
        cwd: cwd.display().to_string(),
        port: 7999,
        env: vec![("HUNTAWAY_X".into(), "a\"b%c$d\\e".into())],
        args: vec!["serve".into(), "--name".into(), "it's 100%".into()],
    };
    std::fs::write(&file, unit_text(&s).unwrap()).unwrap();
    let Ok(out) = std::process::Command::new("systemd-analyze")
        .arg("verify")
        .arg(&file)
        .output()
    else {
        return;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mine: Vec<&str> = text
        .lines()
        .filter(|l| l.contains(file.to_str().unwrap()) || l.contains("huntaway-7999.service"))
        .collect();
    assert!(mine.is_empty(), "{mine:?}");
}
