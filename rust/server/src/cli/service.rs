//! `huntaway install-service`: the systemd user service that runs this host at login.

use std::time::Duration;

use crate::platform::config::{Args, Config, SERVE, process_env};
use crate::update::service::{Spec, install_and_start};

pub async fn run(own: &[String]) -> Result<(), String> {
    let args = Args::read(SERVE, own)?;
    if args.all("port").last().and_then(|p| p.parse::<u16>().ok()).is_none_or(|p| p == 0) {
        return Err("install-service needs the port the host is to listen on (--port N)".into());
    }
    let config = Config::read(&args, own, &process_env)?;
    let mut spec = Spec::of(&config, config.port);
    spec.args = std::iter::once("serve".to_owned()).chain(own.iter().cloned()).collect();
    let health = format!("http://127.0.0.1:{}/api/health", config.port);
    let listening = async { reqwest::Client::new().get(health).timeout(Duration::from_secs(2)).send().await.is_ok() };
    install_and_start(&config, &spec, listening).await
}
