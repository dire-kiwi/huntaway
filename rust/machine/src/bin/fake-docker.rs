//! A stand-in for the Docker CLI as Spaces use it (packages/testing/bin/fake-docker.ts, ported, so `cargo test` needs
//! no node): the server runs it as its Docker when its `HUNTAWAY_DOCKER` names it. It runs no container.
//!
//! It keeps its images and containers in $HUNTAWAY_FAKE_DOCKER_DIR/state.json, logs each command (its arguments, a JSON
//! line) to calls.jsonl there, and gives every container's spacesd port as the number in `spacesd-port` (a fake
//! spacesd's). `docker exec`: a command run through `timeout` (`Spaces.bash`) prints `Linux space <command>` and exits
//! 0, or exits with the number after `exit ` in it; any other (a file written into a home) keeps its standard input in
//! the container's `files`. `down` in the folder makes the engine unreachable; `fail-<command>` (`fail-pull`, say)
//! makes that command fail with what the file says.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

fn fail(s: &str, code: i32) -> ! {
    eprintln!("{s}");
    std::process::exit(code)
}

fn flags(args: &[String], name: &str) -> Vec<String> {
    args.iter()
        .enumerate()
        .filter(|(_, a)| *a == name)
        .map(|(i, _)| args.get(i + 1).cloned().unwrap_or_default())
        .collect()
}

fn split_eq(l: &str) -> (String, String) {
    match l.find('=') {
        Some(i) => (l[..i].to_owned(), l[i + 1..].to_owned()),
        // `slice(0, -1)` and `slice(0)`, as the TypeScript's `indexOf` of -1 gives.
        None => (
            l.chars()
                .take(l.chars().count().saturating_sub(1))
                .collect(),
            l.to_owned(),
        ),
    }
}

struct Fake {
    dir: PathBuf,
    state: Value,
}

impl Fake {
    fn save(&self) {
        let _ = std::fs::write(self.dir.join("state.json"), self.state.to_string());
    }

    fn containers(&mut self) -> &mut Map<String, Value> {
        self.state["containers"]
            .as_object_mut()
            .expect("containers")
    }

    fn named(&mut self, name: &str) -> &mut Value {
        if !self.containers().contains_key(name) {
            fail(
                &format!("Error response from daemon: No such container: {name}"),
                1,
            );
        }
        self.containers().get_mut(name).expect("there")
    }

    fn port(&self) -> String {
        std::fs::read_to_string(self.dir.join("spacesd-port"))
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|_| "1".into())
    }
}

fn shown(c: &Value) -> Value {
    json!({"Name": c["Name"], "State": c["State"], "Config": c["Config"], "NetworkSettings": c["NetworkSettings"]})
}

fn stdin() -> String {
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    s
}

fn main() {
    let dir = std::env::var("HUNTAWAY_FAKE_DOCKER_DIR").unwrap_or_default();
    if dir.is_empty() {
        fail("fake-docker: HUNTAWAY_FAKE_DOCKER_DIR isn't set", 2);
    }
    let dir = Path::new(&dir).to_path_buf();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("calls.jsonl"))
    {
        let _ = writeln!(log, "{}", Value::from(args.clone()));
    }
    let state = std::fs::read_to_string(dir.join("state.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({"images": [], "containers": {}}));
    let mut fake = Fake { dir, state };
    let command = args.first().cloned().unwrap_or_default();
    let fail_file = fake.dir.join(format!("fail-{command}"));
    if fail_file.exists() {
        fail(
            std::fs::read_to_string(&fail_file)
                .unwrap_or_default()
                .trim(),
            1,
        );
    }
    if fake.dir.join("down").exists() {
        fail(
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?",
            1,
        );
    }
    let last = args.last().cloned().unwrap_or_default();
    let mut out = std::io::stdout();
    let mut code = 0;
    match command.as_str() {
        "version" => {
            let _ = out.write_all(b"29.0.0\n");
        }
        "ps" => {
            let label = flags(&args, "--filter")
                .first()
                .cloned()
                .unwrap_or_default();
            let label = label.strip_prefix("label=").unwrap_or(&label).to_owned();
            let (k, v) = split_eq(&label);
            for c in fake.containers().values() {
                if c["Config"]["Labels"][&k].as_str() == Some(v.as_str()) {
                    let name = c["Name"].as_str().unwrap_or("").get(1..).unwrap_or("");
                    let status = if c["State"]["Status"] == "running" {
                        "Up 1 second"
                    } else {
                        "Exited (0) 1 second ago"
                    };
                    let _ = writeln!(out, "{name}\t{status}");
                }
            }
        }
        "inspect" => {
            let names = &args[1..];
            let found: Vec<Value> = names
                .iter()
                .filter_map(|n| fake.containers().get(n).map(shown))
                .collect();
            let _ = writeln!(out, "{}", Value::from(found.clone()));
            if found.len() < names.len() {
                code = 1;
            }
        }
        "image" => {
            let has = fake.state["images"]
                .as_array()
                .is_some_and(|i| i.iter().any(|x| x.as_str() == Some(last.as_str())));
            if !has {
                fail(&format!("Error: No such image: {last}"), 1);
            }
            let _ = out.write_all(b"sha256:fake\n");
        }
        "pull" | "build" => {
            let image = if command == "build" {
                stdin();
                flags(&args, "--tag").first().cloned().unwrap_or_default()
            } else {
                last.clone()
            };
            if let Some(images) = fake.state["images"].as_array_mut() {
                images.push(json!(image));
            }
            fake.save();
        }
        "run" => {
            let name = flags(&args, "--name").first().cloned().unwrap_or_default();
            let mut labels = Map::new();
            for l in flags(&args, "--label") {
                let (k, v) = split_eq(&l);
                labels.insert(k, json!(v));
            }
            let port = fake.port();
            let c = json!({
                "Name": format!("/{name}"),
                "State": {"Status": "running"},
                "Config": {"Image": last, "Env": flags(&args, "--env"), "Labels": labels},
                "NetworkSettings": {"Ports": {"3211/tcp": [{"HostIp": "127.0.0.1", "HostPort": port}]}},
                "files": {},
            });
            fake.containers().insert(name.clone(), c);
            fake.save();
            let _ = writeln!(out, "{name}-id");
        }
        "start" | "stop" => {
            let status = if command == "start" {
                "running"
            } else {
                "exited"
            };
            fake.named(&last)["State"] = json!({"Status": status});
            fake.save();
        }
        "rm" => {
            fake.named(&last);
            fake.containers().remove(&last);
            fake.save();
        }
        "exec" => {
            let rest: Vec<String> = args[1..]
                .iter()
                .filter(|a| *a != "--interactive")
                .cloned()
                .collect();
            let user = if rest.first().map(String::as_str) == Some("--user") {
                2
            } else {
                0
            };
            let name = rest.get(user).cloned().unwrap_or_default();
            let running = fake.named(&name)["State"]["Status"] == "running";
            if !running {
                fail(
                    &format!("Error response from daemon: container {name} is not running"),
                    1,
                );
            }
            let argv = &rest[user + 1..];
            if argv.first().map(String::as_str) == Some("timeout") {
                let command = argv.last().cloned().unwrap_or_default();
                let _ = writeln!(out, "Linux space {command}");
                // `/exit (\d+)/`: the first `exit ` with digits after it.
                for (at, _) in command.match_indices("exit ") {
                    let digits: String = command[at + 5..]
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect();
                    if !digits.is_empty() {
                        code = digits.parse().unwrap_or(0);
                        break;
                    }
                }
            } else {
                let path = argv.last().cloned().unwrap_or_default();
                let contents = stdin();
                fake.named(&name)["files"][path] = json!(contents);
                fake.save();
            }
        }
        other => fail(&format!("fake-docker: {other} isn't faked"), 2),
    }
    let _ = out.flush();
    std::process::exit(code);
}
