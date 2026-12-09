//! `huntaway install-service [serve flags…]` (apps/server/src/cli/installService.ts): install a systemd user service that
//! runs `huntaway serve` with those flags (and this environment's configuring `HUNTAWAY_*` variables), and start it, or
//! restart it if it runs already. For a host that isn't running yet, such as an SSH host. The machine's side is
//! `huntaway_update::service`.

use std::time::Duration;

use huntaway_platform::config::{ServeFlags, ServerConfig};
use huntaway_update::service::{RealSystemd, ServiceConfig, Spec, install_from_cli, kept_env};

/// Whether a host answers on 127.0.0.1:`port`.
fn listening(port: u16) -> bool {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    rt.block_on(async {
        huntaway_platform::http::client()
            .get(format!("http://127.0.0.1:{port}/api/health"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok()
    })
}

/// The exit code: 0, or 1 with `huntaway: <why>` on stderr.
pub fn run(flags: ServeFlags, given: Vec<String>) -> i32 {
    let port = i64::from(flags.port);
    let fail = |reason: String| {
        eprintln!("huntaway: {reason}");
        1
    };
    if !(1..=65535).contains(&port) {
        return fail("install-service needs the port the host is to listen on (--port N)".into());
    }
    let config = match ServerConfig::from_flags(flags) {
        Ok(c) => c,
        Err(e) => return fail(e.0),
    };
    let Some(exe) = config.exe.as_ref().map(|e| e.display().to_string()) else {
        return fail("run install-service through bin/huntaway, which the unit starts".into());
    };
    let mut args = vec!["serve".to_owned()];
    args.extend(given);
    let spec = Spec {
        exe,
        args,
        env: kept_env(&config.huntaway_env),
        shell: config.login_shell.clone(),
        port: port as u16,
        cwd: config.cwd.display().to_string(),
    };
    let systemd = RealSystemd {
        runtime_dir: config.runtime_dir.clone(),
    };
    match install_from_cli(
        &ServiceConfig::of(&config),
        &systemd,
        &spec,
        &|| listening(port as u16),
        &mut |line| println!("{line}"),
    ) {
        Ok(()) => 0,
        Err(reason) => fail(reason),
    }
}
