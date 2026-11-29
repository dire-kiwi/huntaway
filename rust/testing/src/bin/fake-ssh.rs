//! A stand-in `ssh` for SSH links between test servers: scripts/fake-ssh.mjs (packages/testing/bin/fake-ssh.ts with
//! the far end's `ssh-host` chosen) ported to Rust (R9.5), so `rust/server/tests/hosts.rs`'s SSH case runs without
//! Node. The machine at the far end is this one, so nothing is added to an `authorized_keys` and no sshd is needed. It
//! takes ssh's options as the hub gives them, then:
//!
//! - a command (`link` or `ensure`, which ssh would give the target's forced command as SSH_ORIGINAL_COMMAND): runs
//!   `$FAKE_SSH_HOST ssh-host --port $FAKE_SSH_PORT --data-dir $FAKE_SSH_DATA_DIR` with SSH_ORIGINAL_COMMAND set, as
//!   the target's `command="huntaway ssh-host"` line would. FAKE_SSH_HOST is the TypeScript launcher (this checkout's
//!   apps/server/bin/huntaway, the default) or the Rust server (target/debug/huntaway-rs);
//! - `-N … -L 127.0.0.1:<local>:127.0.0.1:<remote>`: forwards connections to the local port to the remote one until
//!   it is killed, as the tunnel would.
//!
//! Each call appends its arguments as a JSON line to $FAKE_SSH_LOG, if set. With FAKE_SSH_REFUSE set it fails as a
//! target that refuses the key does. Its environment can be given in a file, FAKE_SSH_ENV (`NAME=value` lines), for a
//! server whose environment the test doesn't set. All of it is ported.

use std::net::{TcpListener, TcpStream};
use std::process::Command;

use regex::Regex;
use serde_json::json;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn pipe(mut from: TcpStream, mut to: TcpStream) {
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from, &mut to);
        let _ = from.shutdown(std::net::Shutdown::Both);
        let _ = to.shutdown(std::net::Shutdown::Both);
    });
}

fn main() {
    if let Some(file) = env("FAKE_SSH_ENV") {
        let line = Regex::new(r"^(\w+)=(.*)$").expect("the pattern");
        for l in std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("fake-ssh: FAKE_SSH_ENV {file}: {e}"))
            .split('\n')
        {
            if let Some(m) = line.captures(l) {
                // SAFETY: one thread, before anything else runs.
                unsafe { std::env::set_var(&m[1], &m[2]) };
            }
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    huntaway_testing::log("FAKE_SSH_LOG", &json!(args));

    // ssh's options that take a value. OpenSSH takes options after the target too (the hub puts `-N -L …` there): the
    // first argument that is neither an option nor an option's value is the target, the others the command.
    let with_value = ["-i", "-o", "-p", "-L", "-R", "-l", "-F", "-J"];
    let mut forward = None;
    let mut words = vec![];
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if with_value.contains(&arg.as_str()) {
            if arg == "-L" {
                forward = Some(args.get(i + 1).cloned().unwrap_or_default());
            }
            i += 1;
        } else if !arg.starts_with('-') {
            words.push(arg.clone());
        }
        i += 1;
    }
    let target = words.first().cloned().unwrap_or_else(|| "undefined".into());
    let command = words.get(1..).unwrap_or_default().join(" ");

    if env("FAKE_SSH_REFUSE").is_some() {
        eprintln!("{target}: Permission denied (publickey).");
        std::process::exit(255);
    }

    if let Some(forward) = forward {
        let parts: Vec<&str> = forward.split(':').collect();
        let (local, remote) = (
            parts.get(1).copied().unwrap_or(""),
            parts.get(3).copied().unwrap_or(""),
        );
        let listener = TcpListener::bind(format!("127.0.0.1:{local}"))
            .unwrap_or_else(|e| panic!("fake-ssh: listen on {local}: {e}"));
        let remote = remote.to_owned();
        for socket in listener.incoming() {
            let Ok(socket) = socket else { continue };
            let Ok(upstream) = TcpStream::connect(format!("127.0.0.1:{remote}")) else {
                continue;
            };
            let (Ok(s2), Ok(u2)) = (socket.try_clone(), upstream.try_clone()) else {
                continue;
            };
            pipe(socket, upstream);
            pipe(u2, s2);
        }
        return;
    }
    let host = env("FAKE_SSH_HOST").unwrap_or_else(|| {
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/server/bin/huntaway"
        )
        .to_owned()
    });
    let status = Command::new(&host)
        .args([
            "ssh-host",
            "--port",
            &std::env::var("FAKE_SSH_PORT").unwrap_or_else(|_| "7879".into()),
            "--data-dir",
            &std::env::var("FAKE_SSH_DATA_DIR").unwrap_or_default(),
        ])
        .env("SSH_ORIGINAL_COMMAND", command)
        .status();
    std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
}
