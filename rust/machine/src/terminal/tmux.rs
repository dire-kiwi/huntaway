//! The tmux side of terminals (apps/server/src/terminal/tmux.ts), as plain functions: the server's socket, the
//! sessions' names, the arguments and environment every tmux command gets.
//!
//! The sessions live on a tmux server of this data folder's own, reached by its socket's path (`tmux -S <data
//! dir>/tmux.sock`), never by a name (`-L`) and never without one: so they are never the default tmux server's, nor the
//! live board's, nor a test server's, and `TMUX` in the server's environment (a server started inside tmux) can't send
//! a command to the tmux it runs in. The names and the socket are the TypeScript host's, so the sessions one host
//! started are the other's after a switch.

use std::path::{Path, PathBuf};

/// The socket's file in the data folder.
pub const SOCKET: &str = "tmux.sock";

/// The longest socket path a Unix socket takes (`sun_path` is 104 bytes on macOS, 108 on Linux, with its NUL).
pub const MAX_SOCKET_PATH: usize = 103;

/// This data folder's tmux server's socket (`huntaway_store::DataDir::tmux_socket`).
pub fn socket_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET)
}

/// Every tmux command's first arguments: this data folder's server, by its socket's path.
pub fn server_args(socket: &Path) -> Vec<String> {
    vec!["-S".into(), socket.to_string_lossy().into_owned()]
}

/// Why the socket can't be used, or None.
pub fn socket_problem(socket: &Path) -> Option<String> {
    let path = socket.to_string_lossy();
    (path.len() > MAX_SOCKET_PATH).then(|| {
        format!(
            "the data folder's path is too long for tmux's socket ({path}): terminals need a shorter one"
        )
    })
}

/// `ia-<task>` for the task's shell, `ia-<task>~<tool>` for a tool (the old names, kept: sessions outlive the switch).
pub fn session_name(task: &str, tool: Option<&str>) -> String {
    match tool {
        None => format!("ia-{task}"),
        Some(tool) => format!("ia-{task}~{tool}"),
    }
}

/// `=name` matches the session exactly instead of by prefix.
pub fn target(task: &str, tool: Option<&str>) -> String {
    format!("={}", session_name(task, tool))
}

/// What a session of ours is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOf {
    pub task: String,
    pub tool: Option<String>,
}

/// The task and tool a session of ours is for, or None for one that isn't ours.
pub fn parse_session(name: &str) -> Option<SessionOf> {
    let rest = name.strip_prefix("ia-")?;
    let (task, tool) = match rest.find('~') {
        None => (rest, None),
        Some(at) => (&rest[..at], Some(rest[at + 1..].to_owned())),
    };
    (!task.is_empty()).then(|| SessionOf {
        task: task.to_owned(),
        tool,
    })
}

/// A session and how many clients are attached to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub attached: i64,
}

/// `list-sessions -F "#{session_name} #{session_attached}"`: each session and how many clients are attached to it.
pub fn parse_sessions(out: &str) -> Vec<Listed> {
    out.split('\n')
        .filter_map(|line| {
            let at = line.rfind(' ')?;
            Some(Listed {
                name: line[..at].to_owned(),
                attached: parse_int(&line[at + 1..]).unwrap_or(0),
            })
        })
        .collect()
}

/// `Number.parseInt(s, 10)`: the leading digits (with a sign), None for none.
fn parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let (sign, digits) = match s.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, s.strip_prefix('+').unwrap_or(s)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse::<i64>().ok().map(|n| sign * n)
}

/// tmux's environment over the server's: an agent's (`agent_env`, without this server's settings and secrets: shells
/// inherit the tmux server's environment, and a `huntaway serve` typed there mustn't pick them up), without `TMUX` (it
/// works when this server itself runs inside tmux), and a terminal that does colour.
pub fn tmux_env(agent_env: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    let mut env = agent_env;
    for (k, v) in [
        ("TMUX", None),
        ("TMUX_PANE", None),
        ("TERM", Some("xterm-256color")),
        ("COLORTERM", Some("truecolor")),
        ("TERM_PROGRAM", Some("huntaway")),
    ] {
        env.retain(|(name, _)| name != k);
        env.push((k.to_owned(), v.map(str::to_owned)));
    }
    env
}

/// Runs a tool in the user's login shell (so its PATH is the one their shells see). If it fails, the message stays on
/// screen until Enter instead of the session vanishing.
pub const TOOL_WRAPPER: &str = r#""${SHELL:-/bin/sh}" -lc "$IA_TOOL_COMMAND"; s=$?; [ "$s" -eq 0 ] || { printf '\n%s exited with status %d. Press Enter to close.' "$IA_TOOL_NAME" "$s"; read -r _; }"#;

/// A terminal's size from the socket's query: 2 to 1000, else `otherwise`.
pub fn size(value: Option<&str>, otherwise: u16) -> u16 {
    value
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| (2..=1000).contains(n))
        .map_or(otherwise, |n| n as u16)
}

/// A resize the client asked for, clamped to 1000, or None for one that makes no sense. `cols` and `rows` are the
/// frame's numbers as JSON gave them (an `Int` in the contract: a fraction is refused).
pub fn resize(cols: f64, rows: f64) -> Option<(u16, u16)> {
    let ok = |n: f64| n.fract() == 0.0 && n > 1.0 && n <= 65535.0;
    (ok(cols) && ok(rows)).then(|| (cols.min(1000.0) as u16, rows.min(1000.0) as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    // tmux.test.ts
    #[test]
    fn is_the_data_folders_own_server_by_its_sockets_path_and_never_by_a_name() {
        let sock = socket_path(Path::new("/home/u/.local/share/huntaway-effect/"));
        assert_eq!(
            sock,
            Path::new("/home/u/.local/share/huntaway-effect/tmux.sock")
        );
        assert_eq!(
            server_args(&sock),
            ["-S", "/home/u/.local/share/huntaway-effect/tmux.sock"]
        );
        assert_eq!(socket_problem(&sock), None);
        let long = socket_path(&Path::new("/tmp").join("x".repeat(100)));
        assert!(socket_problem(&long).unwrap().contains("too long"));
        let env = tmux_env(vec![("HUNTAWAY_TOKEN".into(), None)]);
        let has = |name: &str, v: Option<&str>| {
            env.iter().any(|(k, val)| k == name && val.as_deref() == v)
        };
        assert!(has("TMUX", None) && has("TMUX_PANE", None) && has("HUNTAWAY_TOKEN", None));
        assert!(has("TERM", Some("xterm-256color")) && has("COLORTERM", Some("truecolor")));
    }

    #[test]
    fn names_a_tasks_sessions_as_the_old_server_did_and_reads_them_back() {
        assert_eq!(session_name("t1", None), "ia-t1");
        assert_eq!(session_name("t1", Some("lg")), "ia-t1~lg");
        assert_eq!(target("t1", Some("lg")), "=ia-t1~lg");
        assert_eq!(
            parse_session("ia-t1~lg"),
            Some(SessionOf {
                task: "t1".into(),
                tool: Some("lg".into())
            })
        );
        assert_eq!(
            parse_session("ia-t1"),
            Some(SessionOf {
                task: "t1".into(),
                tool: None
            })
        );
        assert_eq!(parse_session("work"), None);
        assert_eq!(parse_session("ia-"), None);
        assert_eq!(
            parse_sessions("ia-t1 0\nmy session 2\n"),
            [
                Listed {
                    name: "ia-t1".into(),
                    attached: 0
                },
                Listed {
                    name: "my session".into(),
                    attached: 2
                }
            ]
        );
    }

    #[test]
    fn takes_sizes_of_2_to_1000_from_the_sockets_query_and_clamps_a_resize() {
        assert_eq!(size(Some("120"), 80), 120);
        assert_eq!(size(Some("1"), 80), 80);
        assert_eq!(size(Some("1001"), 80), 80);
        assert_eq!(size(Some("12x"), 80), 80);
        assert_eq!(size(None, 24), 24);
        assert_eq!(resize(5000.0, 40.0), Some((1000, 40)));
        assert_eq!(resize(1.0, 40.0), None);
        assert_eq!(resize(80.5, 40.0), None);
        assert_eq!(resize(70000.0, 40.0), None);
    }

    #[test]
    fn the_tool_wrapper_is_the_typescripts() {
        // The TS source's template literal, its escapes undone.
        assert!(TOOL_WRAPPER.starts_with(r#""${SHELL:-/bin/sh}" -lc "$IA_TOOL_COMMAND"; s=$?;"#));
        assert!(
            TOOL_WRAPPER.contains(r"printf '\n%s exited with status %d. Press Enter to close.'")
        );
    }
}
