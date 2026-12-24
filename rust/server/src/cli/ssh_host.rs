//! `huntaway ssh-host`: the one command a hub's SSH key may run here. It says which host this machine has, and its token.

use std::time::Duration;

use serde_json::{Value, json};

use crate::platform::config::{Args, Config, DEFAULT_PORT, Flag, SERVE, expand, process_env};

pub const FLAGS: &[Flag] = &[
    Flag { name: "port", env: "", value: true, about: "The port the host listens on here (default 7879)" },
    Flag { name: "data-dir", env: "HUNTAWAY_DATA_DIR", value: true, about: "Its data folder (default ~/.local/share/huntaway-effect)" },
];

pub async fn run(own: &[String]) -> Result<(), String> {
    let args = Args::read(FLAGS, own)?;
    let port: u16 = match args.text("port", &process_env, FLAGS) {
        Some(port) => port.parse().map_err(|_| format!("--port {port} isn't a port"))?,
        None => DEFAULT_PORT,
    };
    let config = Config::read(&Args::read(SERVE, &[])?, &[], &process_env)?;
    let dir = args.text("data-dir", &process_env, FLAGS).map_or(config.data_dir, |d| expand(&d, &config.home));
    let http = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let is_up = async || {
        let answer = http.get(format!("{base}/api/health")).timeout(Duration::from_secs(3)).send().await;
        answer.is_ok_and(|a| a.status().is_success())
    };
    // A link that is set up asks once; one that comes back may have come before the host is up again.
    let waits = process_env("SSH_ORIGINAL_COMMAND").as_deref() != Some("link");
    let since = std::time::Instant::now();
    while !is_up().await {
        if !waits || since.elapsed() > Duration::from_secs(15) {
            return Err(format!(
                "no host is running on port {port}: start one on this machine (`huntaway install-service --host 127.0.0.1 --port {port}` runs it as a user service)"
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let token = std::fs::read_to_string(format!("{dir}/auth_token")).map_err(|_| format!("no auth_token in {dir}"))?;
    let refused = || format!("the host on port {port} didn't accept the token in {dir}");
    let info = super::rpc::ask(&http, &base, token.trim(), "host.info", &Value::Null).await.ok_or_else(refused)?;
    println!("{}", json!({"info": info, "port": port, "started": false, "token": token.trim()}));
    Ok(())
}
