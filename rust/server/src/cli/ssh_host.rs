//! `huntaway ssh-host [--port N] [--data-dir D]` (apps/server/src/cli/sshHost.ts; inventory 05 §2.2, §5, §9): the forced
//! command an SSH target runs for a hub's key. One JSON line about the host on `port` here, `{"info":…,"port":…,
//! "started":false,"token":…}`; with `SSH_ORIGINAL_COMMAND=link` it doesn't wait for a host that is down, otherwise up
//! to 15 s, through a restart. The token is the data folder's `auth_token`.

use std::time::Duration;

use serde_json::Value;

const WAIT: Duration = Duration::from_secs(15);

async fn healthy(http: &reqwest::Client, base: &str) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(3),
            http.get(format!("{base}/api/health")).send()
        )
        .await,
        Ok(Ok(r)) if r.status().is_success()
    )
}

/// One `host.info` over HTTP with `token`.
async fn host_info(http: &reqwest::Client, base: &str, token: &str) -> Option<Value> {
    let request =
        serde_json::json!({ "_tag": "Request", "id": "0", "tag": "host.info", "headers": [] });
    let body = http
        .post(format!("{base}/api/rpc"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/ndjson")
        .body(format!("{request}\n"))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    body.lines()
        .filter_map(|l| huntaway_protocol::json_text::from_str::<Value>(l).ok())
        .find(|m| m["_tag"] == "Exit")
        .filter(|m| m["exit"]["_tag"] == "Success")
        .map(|m| m["exit"]["value"].clone())
}

async fn ssh_host(port: i64, data_dir: Option<String>) -> Result<String, String> {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let data_home =
        std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
    let data_dir = data_dir
        .or_else(|| std::env::var("HUNTAWAY_DATA_DIR").ok())
        .unwrap_or_else(|| format!("{data_home}/huntaway-effect"));
    let original = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    let base = format!("http://127.0.0.1:{port}");
    let http = huntaway_platform::http::client();
    let up = if original == "link" {
        healthy(&http, &base).await
    } else {
        tokio::time::timeout(WAIT, async {
            while !healthy(&http, &base).await {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .is_ok()
    };
    if !up {
        return Err(format!(
            "no host is running on port {port}: start one on this machine (`huntaway install-service --host 127.0.0.1 --port {port}` runs it as a user service)"
        ));
    }
    let token = std::fs::read_to_string(format!("{data_dir}/auth_token"))
        .map(|t| t.trim().to_owned())
        .map_err(|_| format!("no auth_token in {data_dir}"))?;
    let info = host_info(&http, &base, &token)
        .await
        .ok_or_else(|| format!("the host on port {port} didn't accept the token in {data_dir}"))?;
    let mut line = serde_json::Map::new();
    line.insert("info".into(), info);
    line.insert("port".into(), Value::from(port));
    line.insert("started".into(), Value::Bool(false));
    line.insert("token".into(), Value::String(token));
    Ok(Value::Object(line).to_string())
}

/// `huntaway ssh-host`: the exit code.
pub fn run(port: i64, data_dir: Option<String>) -> i32 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    match rt.block_on(ssh_host(port, data_dir)) {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(reason) => {
            eprintln!("huntaway ssh-host: {reason}");
            1
        }
    }
}
