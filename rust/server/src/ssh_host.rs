//! `huntaway-rs ssh-host [--port N] [--data-dir D]` (apps/server/src/cli/sshHost.ts; inventory 05 §2.2, §5, §9): the
//! forced command an SSH target runs for the hub's key (`command="huntaway ssh-host" ssh-ed25519 …` in its
//! authorized_keys). It prints one JSON line about the host running on `port` here: `{ info, port, started: false,
//! token }`. With `SSH_ORIGINAL_COMMAND=link` (the hub adding the host) it does not wait for a host that is down;
//! otherwise it waits up to 15 s, through a restart. It reads the board token from the data folder's `auth_token`, so a
//! host run with `--token` cannot be linked this way. It never starts a host.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

/// How long it waits for a host that is down to come back.
const WAIT: Duration = Duration::from_secs(15);

/// The data folder: the one given, else `HUNTAWAY_DATA_DIR`, else `$XDG_DATA_HOME/huntaway-effect`.
fn data_dir(given: Option<PathBuf>) -> PathBuf {
    if let Some(d) = given {
        return d;
    }
    if let Some(d) = std::env::var_os("HUNTAWAY_DATA_DIR") {
        return d.into();
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/".into());
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home).join(".local/share"));
    data_home.join("huntaway-effect")
}

/// `host.info` over HTTP with `token`, as the server answered it.
async fn host_info(client: &reqwest::Client, base: &str, token: &str) -> Option<Value> {
    let line = json!({
        "_tag": "Request",
        "id": "0",
        "tag": "host.info",
        "payload": null,
        "headers": [["authorization", format!("Bearer {token}")]],
    })
    .to_string()
        + "\n";
    let text = client
        .post(format!("{base}/api/rpc"))
        .header("content-type", "application/ndjson")
        .body(line)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    text.lines().find_map(|l| {
        let m: Value = serde_json::from_str(l).ok()?;
        if m.get("_tag")? != "Exit" {
            return None;
        }
        let exit = m.get("exit")?;
        (exit.get("_tag")? == "Success").then(|| exit.get("value").cloned().unwrap_or(Value::Null))
    })
}

/// Runs it: the exit code (1, saying why on stderr, when it can't say).
pub async fn run(port: u16, given: Option<PathBuf>) -> i32 {
    let dir = data_dir(given);
    let original = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    let healthy = || async {
        client
            .get(format!("{base}/api/health"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    };
    let up = if original == "link" {
        healthy().await
    } else {
        tokio::time::timeout(WAIT, async {
            while !healthy().await {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .is_ok()
    };
    let failed = |reason: String| {
        eprintln!("huntaway ssh-host: {reason}");
        1
    };
    if !up {
        return failed(format!(
            "no host is running on port {port}: start one on this machine (`huntaway install-service --host 127.0.0.1 --port {port}` runs it as a user service)"
        ));
    }
    let Ok(token) = std::fs::read_to_string(dir.join("auth_token")).map(|t| t.trim().to_owned())
    else {
        return failed(format!("no auth_token in {}", dir.display()));
    };
    let Some(info) = host_info(&client, &base, &token).await else {
        return failed(format!(
            "the host on port {port} didn't accept the token in {}",
            dir.display()
        ));
    };
    println!(
        "{}",
        json!({ "info": info, "port": port, "started": false, "token": token })
    );
    0
}
