//! Running other programs to their end: their output as text, a time limit, and nothing left behind when it is given up.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::text::{head, secs};

pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Out {
    /// Its exit code, or 128 and the signal that ended it.
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// What it said went wrong: its error output, else its output, else its code.
    pub fn why(&self) -> String {
        [&self.stderr, &self.stdout].iter().find_map(|s| super::text::some(s)).unwrap_or_else(|| format!("it exited with {}", self.code))
    }
}

/// A program and how to run it.
#[derive(Clone, Debug, Default)]
pub struct Proc {
    program: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, Option<String>)>,
    stdin: Option<Vec<u8>>,
    limit: Option<Duration>,
}

pub fn proc(program: &str) -> Proc {
    Proc { program: program.to_owned(), ..Proc::default() }
}

/// Changes a program's environment: a variable without a value is taken out of it.
pub fn set_env(command: &mut Command, env: impl IntoIterator<Item = (String, Option<String>)>) {
    for (name, value) in env {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

impl Proc {
    #[must_use]
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }
    #[must_use]
    pub fn args<S: Into<String>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }
    #[must_use]
    pub fn cwd(mut self, dir: impl Into<String>) -> Self {
        self.cwd = Some(dir.into());
        self
    }
    #[must_use]
    pub fn env(mut self, name: &str, value: impl Into<String>) -> Self {
        self.env.push((name.to_owned(), Some(value.into())));
        self
    }
    #[must_use]
    pub fn without(mut self, name: &str) -> Self {
        self.env.push((name.to_owned(), None));
        self
    }
    /// Variables to set, and to take out where they are none.
    #[must_use]
    pub fn envs(mut self, env: impl IntoIterator<Item = (String, Option<String>)>) -> Self {
        self.env.extend(env);
        self
    }
    #[must_use]
    pub fn stdin(mut self, text: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(text.into());
        self
    }
    /// A minute, unless it says otherwise.
    #[must_use]
    pub fn limit(mut self, limit: Duration) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        set_env(&mut command, self.env.iter().cloned());
        command
    }

    fn name(&self) -> String {
        head(&[std::slice::from_ref(&self.program), &self.args].concat().join(" "), 200).to_owned()
    }

    /// To its end, and what it wrote as text.
    pub async fn run(self) -> Result<Out, String> {
        let (code, (stdout, _), stderr) = self.bytes(MAX_OUTPUT).await?;
        Ok(Out { code, stdout: String::from_utf8_lossy(&stdout).into_owned(), stderr })
    }

    /// To its end: its exit code, at most `max` bytes of what it wrote (and whether there was more), and its errors.
    pub async fn bytes(self, max: usize) -> Result<(i32, (Vec<u8>, bool), String), String> {
        let limit = self.limit.unwrap_or_else(|| secs(60));
        let mut command = self.command();
        command.stdin(if self.stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        let mut child = command.spawn().map_err(|e| format!("{}: {e}", self.name()))?;
        let mut group = Group(child.id());
        let (mut input, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let write = async {
            if let (Some(pipe), Some(text)) = (&mut input, &self.stdin) {
                let _ = pipe.write_all(text).await;
            }
            drop(input.take());
        };
        let all = async { tokio::join!(write, collect(out, max), collect(err, MAX_OUTPUT), child.wait()) };
        match tokio::time::timeout(limit, all).await {
            Err(_) => Err(format!("{}: timed out after {}s", self.name(), limit.as_secs())),
            Ok(((), stdout, stderr, status)) => {
                group.0 = None;
                let status = status.map_err(|e| format!("{}: {e}", self.name()))?;
                Ok((code(status), stdout, String::from_utf8_lossy(&stderr.0).into_owned()))
            }
        }
    }
}

pub fn code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// A process group that goes when this does, unless it was let go.
pub struct Group(Option<u32>);
impl Group {
    pub fn of(pid: Option<u32>) -> Self {
        Self(pid)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            signal_group(pid, libc::SIGKILL);
        }
    }
}

pub fn signal_group(pid: u32, signal: i32) -> bool {
    signal_to(-i64::from(pid), signal)
}
pub fn signal(pid: u32, signal: i32) -> bool {
    signal_to(i64::from(pid), signal)
}
fn signal_to(pid: i64, signal: i32) -> bool {
    // Never 0 or -1 (this process's own group, and every process).
    let Ok(pid) = i32::try_from(pid) else { return false };
    if (-1..=1).contains(&pid) {
        return false;
    }
    // SAFETY: a plain system call on a number.
    unsafe { libc::kill(pid, signal) == 0 }
}
pub fn alive(pid: u32) -> bool {
    signal(pid, 0)
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, max: usize) -> (Vec<u8>, bool) {
    let (mut all, mut more) = (Vec::new(), false);
    let Some(mut pipe) = pipe else { return (all, more) };
    let mut chunk = vec![0; 64 * 1024];
    while let Ok(n) = pipe.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        // The rest is read and let go, so that the program can finish.
        let taken = n.min(max - all.len());
        all.extend_from_slice(&chunk[..taken]);
        more |= taken < n;
    }
    (all, more)
}

/// Whether a program is there: a path that exists, or a name in one of `path`'s folders.
pub fn on_path(path: &str, program: &str) -> bool {
    find_on_path(path, program).is_some()
}
pub fn find_on_path(path: &str, program: &str) -> Option<String> {
    if program.contains('/') {
        return std::path::Path::new(program).exists().then(|| program.to_owned());
    }
    path.split(':').filter(|d| !d.is_empty()).map(|d| format!("{d}/{program}")).find(|p| std::path::Path::new(p).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_to_its_end() {
        let out = proc("sh").args(["-c", "cat; echo no >&2; exit 3"]).stdin("hello").run().await.unwrap();
        assert_eq!(out, Out { code: 3, stdout: "hello".into(), stderr: "no\n".into() });
        assert_eq!(out.why(), "no");
        assert!(proc("no-such-program-here").run().await.unwrap_err().contains("no-such-program-here"));
    }

    #[tokio::test]
    async fn is_ended_with_what_it_started() {
        let why = proc("sh").args(["-c", "sleep 60 & wait"]).limit(Duration::from_millis(50)).run().await.unwrap_err();
        assert!(why.contains("timed out"));
    }
}
