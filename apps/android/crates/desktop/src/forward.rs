//! A server of a task on another computer, made one of this computer's: `tailcat forward`, run here and ended with the
//! app (apps/desktop/src/main/forwards.ts).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How long it may take until the port is there.
const START: Duration = Duration::from_secs(30);
/// Runs what follows, and kills it with all it started once this app is gone: then its input ends.
const WATCHDOG: &str = "exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) >/dev/null 2>&1 & exec 3<&-; exec \"$@\"";

/// A server that was shared, by the host it is on and its port there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Of {
    pub board: String,
    pub host: String,
    pub port: u16,
}

struct Running {
    address: String,
    url: String,
    child: Child,
    /// It ends with this.
    _held: Option<ChildStdin>,
}

/// The ports that are forwarded here. One lock is held while one starts, so none is started twice.
#[derive(Clone, Default)]
pub struct Forwards(Arc<Mutex<HashMap<Of, Running>>>);

/// Where a share is reached: `address` is as tailcat gives it.
pub fn is_address(address: &str) -> bool {
    let rest = address.strip_prefix("tc").unwrap_or_default();
    (8..=1024).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Where it says that it forwards the port from.
fn forwarded_at(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = line.strip_prefix('#').unwrap_or(line).trim_start();
    let at = line.strip_prefix("forwarding ")?.split_once(" ->")?.0;
    let port = at.strip_prefix("127.0.0.1:").or_else(|| at.strip_prefix("[::1]:"))?;
    port.parse::<u16>().ok().map(|_| at)
}

enum Failed {
    /// The port here is another program's.
    Taken,
    Why(String),
}

fn stop(mut child: Child) {
    // Its own group: the watchdog and tailcat.
    #[cfg(unix)]
    if let Some(pid) = i32::try_from(child.id()).ok().and_then(rustix::process::Pid::from_raw) {
        let _gone = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _gone = child.kill();
    let _reaped = child.wait();
}

fn attempt(bin: &str, path: &str, address: &str, port: u16, local: u16) -> Result<Running, Failed> {
    let missing = || Failed::Why(format!("tailcat isn't installed on this computer (looked for {bin}): see https://tailscale.com/tailcat"));
    let mut command = if cfg!(unix) {
        let mut command = Command::new("bash");
        command.args(["-c", WATCHDOG, "huntaway-tailcat", bin]);
        command
    } else {
        Command::new(bin)
    };
    command.args(["forward", address, &format!("{local}:{port}")]).env("PATH", path).env_remove(crate::BOARD).env_remove(crate::AT);
    command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|why| if why.kind() == ErrorKind::NotFound { missing() } else { Failed::Why(why.to_string()) })?;
    let held = child.stdin.take();
    let said = child.stderr.take();
    let (tell, told) = channel();
    let _started = rune::task::spawn("tailcat-output", move || read(said, &tell));
    match told.recv_timeout(START) {
        Ok(Ok(at)) => Ok(Running { address: address.to_owned(), url: format!("http://{at}/"), child, _held: held }),
        Ok(Err(last)) => {
            // It has closed its output, so it is on its way out.
            let code = child.wait().ok().and_then(|status| status.code());
            Err(match () {
                () if code == Some(127) => missing(),
                () if local != 0 && last.starts_with("listen on ") => Failed::Taken,
                () if last.is_empty() => Failed::Why("tailcat stopped before it forwarded the port".into()),
                () => Failed::Why(format!("tailcat: {last}")),
            })
        }
        Err(_) => {
            stop(child);
            Err(Failed::Why("tailcat didn't forward the port in time".into()))
        }
    }
}

/// Tells where the port is, or the last that was said before the end. It goes on reading, or tailcat would wait for it.
fn read(said: Option<std::process::ChildStderr>, tell: &Sender<Result<String, String>>) {
    let mut last = String::new();
    for line in said.into_iter().flat_map(|said| BufReader::new(said).lines()).map_while(Result::ok) {
        if let Some(at) = forwarded_at(&line) {
            let _gone = tell.send(Ok(at.to_owned()));
        }
        let line = line.trim_start_matches('#').trim();
        if !line.is_empty() {
            line.clone_into(&mut last);
        }
    }
    let _gone = tell.send(Err(last));
}

impl Forwards {
    /// The page of the server on this computer, which is `localhost:<port>` as it is there when that is free. Slow.
    pub fn forward(&self, of: &Of, address: &str, bin: Option<PathBuf>, path: &str) -> Result<String, String> {
        if !is_address(address) {
            return Err("That isn't a tailcat address.".into());
        }
        let bin = bin.map_or_else(|| "tailcat".to_owned(), |bin| bin.display().to_string());
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(had) = all.get_mut(of) {
            if had.address == address && matches!(had.child.try_wait(), Ok(None)) {
                return Ok(had.url.clone());
            }
            if let Some(old) = all.remove(of) {
                stop(old.child);
            }
        }
        let run = attempt(&bin, path, address, of.port, of.port).or_else(|why| match why {
            Failed::Taken => attempt(&bin, path, address, of.port, 0),
            Failed::Why(_) => Err(why),
        });
        let run = run.map_err(|why| match why {
            Failed::Taken => "Another program has the port on this computer.".to_owned(),
            Failed::Why(why) => why,
        })?;
        let url = run.url.clone();
        all.insert(of.clone(), run);
        Ok(url)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::local::place::tests::Folder;

    /// It takes any port but 5173, and says so as tailcat does.
    const FAKE: &str = r##"#!/bin/sh
echo "$2 $3" >> "$(dirname "$0")/runs"
case "$2" in tcBROKEN*) echo "# no such share" >&2; exit 1;; tcQUIET*) exit 1;; esac
case "$3" in 5173:*) echo "listen on 127.0.0.1:5173: address already in use" >&2; exit 1;; 0:*) p=40001;; *) p=${3%%:*};; esac
echo "# forwarding 127.0.0.1:$p -> remote localhost:${3##*:}" >&2
exec sleep 600
"##;
    const PATH: &str = "/usr/bin:/bin";

    fn of(port: u16) -> Of {
        Of { board: "http://127.0.0.1:1".into(), host: "studio".into(), port }
    }

    #[test]
    fn a_port_is_the_same_one_here_when_it_is_free_and_forwarded_once() {
        let dir = Folder::new("tailcat");
        let bin = dir.put("tailcat", FAKE);
        assert!(std::fs::set_permissions(&bin, PermissionsExt::from_mode(0o755)).is_ok());
        let all = Forwards::default();
        let forward = |port, address: &str| all.forward(&of(port), address, Some(bin.clone()), PATH);
        assert_eq!(forward(8080, "tcAAAAAAAAAA").as_deref(), Ok("http://127.0.0.1:8080/"));
        assert_eq!(forward(8080, "tcAAAAAAAAAA").as_deref(), Ok("http://127.0.0.1:8080/"));
        assert_eq!(forward(5173, "tcAAAAAAAAAA").as_deref(), Ok("http://127.0.0.1:40001/"), "5173 is taken here");
        assert_eq!(forward(8080, "tcBBBBBBBBBB").as_deref(), Ok("http://127.0.0.1:8080/"), "it was shared again");
        let runs = std::fs::read_to_string(dir.0.join("runs")).unwrap_or_default();
        let want = ["tcAAAAAAAAAA 8080:8080", "tcAAAAAAAAAA 5173:5173", "tcAAAAAAAAAA 0:5173", "tcBBBBBBBBBB 8080:8080"];
        assert_eq!(runs.lines().collect::<Vec<_>>(), want);
        assert_eq!(forward(81, "tcBROKENBROKEN"), Err("tailcat: no such share".into()));
        assert_eq!(forward(81, "tcQUIETQUIET"), Err("tailcat stopped before it forwarded the port".into()));
        assert_eq!(forward(81, "tc; rm"), Err("That isn't a tailcat address.".into()));
        let ended = std::mem::take(&mut *all.0.lock().unwrap_or_else(PoisonError::into_inner));
        for (_, mut run) in ended {
            // As when the app is gone.
            drop(run._held.take());
            assert!(run.child.wait().is_ok_and(|status| status.code().is_none()), "the watchdog kills it");
        }
    }

    #[test]
    fn one_without_tailcat_says_where_to_get_it() {
        let why = Forwards::default().forward(&of(80), "tcAAAAAAAAAA", Some("/none/tailcat".into()), PATH);
        assert!(why.is_err_and(|why| why.starts_with("tailcat isn't installed on this computer (looked for /none/tailcat)")));
    }

    #[test]
    fn what_tailcat_says_is_read() {
        assert_eq!(forwarded_at("# forwarding 127.0.0.1:5173 -> remote localhost:5173"), Some("127.0.0.1:5173"));
        assert_eq!(forwarded_at("forwarding [::1]:80 -> x"), Some("[::1]:80"));
        assert_eq!(forwarded_at("# forwarding example.com:80 -> x"), None);
        assert!(is_address("tcAbc-_123456") && !is_address("tcshort") && !is_address("xcAAAAAAAAAA"));
    }
}
