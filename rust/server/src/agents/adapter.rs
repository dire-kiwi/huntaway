//! What the programs that stand between the board and an agent's own protocol have in common: the lines a run is given on
//! its input, and an agent's process that is spoken with in lines of JSON.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

use crate::platform::lock::held;
use crate::platform::proc::{signal, signal_group};

/// A line of the board's to a run.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    User { id: String, text: String },
    Interrupt,
    Response { id: Value, result: Value, error: Value },
}

fn input_of(line: &str) -> Option<Input> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v["type"].as_str()? {
        "user" => {
            let content = &v["message"]["content"];
            let parts = || content.as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n\n");
            Some(Input::User { id: v["uuid"].as_str().unwrap_or_default().to_owned(), text: content.as_str().map_or_else(parts, str::to_owned) })
        }
        "control_request" if v["request"]["subtype"] == "interrupt" => Some(Input::Interrupt),
        "codex_response" if v.get("id").is_some() => Some(Input::Response { id: v["id"].clone(), result: v["result"].clone(), error: v["error"].clone() }),
        _ => None,
    }
}

/// Reads what a run starts with: all of its input, or the first line of it, with what comes after that.
pub async fn read_input(mut from: impl AsyncRead + Unpin + Send + 'static, streaming: bool) -> Result<(String, mpsc::UnboundedReceiver<Input>), String> {
    let (send, mut inputs) = mpsc::unbounded_channel();
    if !streaming {
        let mut all = vec![];
        let _ = from.read_to_end(&mut all).await;
        return Ok((String::from_utf8_lossy(&all).into_owned(), inputs));
    }
    tokio::spawn(each_line(from, move |line| {
        if let Some(input) = input_of(&line) {
            let _ = send.send(input);
        }
    }));
    match inputs.recv().await {
        Some(Input::User { text, .. }) => Ok((text, inputs)),
        _ => Err("the run's input didn't start with the prompt".into()),
    }
}

async fn each_line(from: impl AsyncRead + Unpin, mut each: impl FnMut(String)) {
    let mut from = BufReader::new(from);
    let mut line = vec![];
    while let Ok(1..) = from.read_until(b'\n', &mut line).await {
        each(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']).to_owned());
        line.clear();
    }
}

/// What a message of the user's is said back as, once the agent has it.
pub fn replayed(id: &str, text: &str) -> Value {
    json!({"type": "user", "isReplay": true, "uuid": id, "message": {"role": "user", "content": text}})
}

/// Where an adapter's lines and warnings go.
#[derive(Clone)]
pub struct Out {
    pub line: Arc<dyn Fn(&Value) + Send + Sync>,
    pub warn: Arc<dyn Fn(&str) + Send + Sync>,
}
impl Out {
    /// The program's own output and error output.
    pub fn standard() -> Self {
        use std::io::Write;
        let line = |v: &Value| {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{v}").and_then(|()| out.flush());
        };
        Self { line: Arc::new(line), warn: Arc::new(|why: &str| drop(writeln!(std::io::stderr(), "{why}"))) }
    }
    pub fn emit(&self, value: &Value) {
        (self.line)(value);
    }
    pub fn warn(&self, why: &str) {
        (self.warn)(why);
    }
    #[cfg(test)]
    pub fn kept() -> (Self, Kept) {
        let kept = Kept::default();
        let (lines, warnings) = (kept.lines.clone(), kept.warnings.clone());
        let out = Self { line: Arc::new(move |v: &Value| held(&lines).push(v.clone())), warn: Arc::new(move |w: &str| held(&warnings).push(w.to_owned())) };
        (out, kept)
    }
}
#[cfg(test)]
#[derive(Clone, Default)]
pub struct Kept {
    pub lines: Arc<Mutex<Vec<Value>>>,
    pub warnings: Arc<Mutex<Vec<String>>>,
}

fn said(status: std::io::Result<std::process::ExitStatus>) -> String {
    use std::os::unix::process::ExitStatusExt;
    let name = |n: i32| match n {
        libc::SIGKILL => "SIGKILL".to_owned(),
        libc::SIGTERM => "SIGTERM".to_owned(),
        libc::SIGINT => "SIGINT".to_owned(),
        libc::SIGABRT => "SIGABRT".to_owned(),
        libc::SIGSEGV => "SIGSEGV".to_owned(),
        n => n.to_string(),
    };
    match status {
        Ok(s) => s.signal().map_or_else(|| format!("exit status: {}", s.code().unwrap_or_default()), |n| format!("signal: {}", name(n))),
        Err(e) => e.to_string(),
    }
}

/// An agent's process. It is ended when this is dropped.
pub struct Process {
    pid: Option<u32>,
    /// Whether it leads a group of its own, which ends with it.
    leads: bool,
    input: Option<mpsc::UnboundedSender<String>>,
    exit: watch::Receiver<Option<String>>,
}

type Each = Box<dyn FnMut(String) + Send>;
impl Process {
    /// Starts it, with what is done with each line of its output, and of its errors, which are ours otherwise.
    pub fn start(mut command: Command, leads: bool, out: Each, err: Option<Each>) -> std::io::Result<Self> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(if err.is_some() { Stdio::piped() } else { Stdio::inherit() });
        if leads {
            command.process_group(0);
        }
        let mut child = command.spawn()?;
        let pid = child.id();
        let (input, mut lines) = mpsc::unbounded_channel::<String>();
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                while let Some(line) = lines.recv().await {
                    if stdin.write_all(line.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(each_line(stdout, out));
        }
        let errors = child.stderr.take().zip(err).map(|(stderr, err)| tokio::spawn(each_line(stderr, err)));
        let (ended, exit) = watch::channel(None);
        tokio::spawn(async move {
            let status = child.wait().await;
            // Its last errors say why, though something it left behind may keep them open.
            if let Some(errors) = errors {
                let _ = tokio::time::timeout(Duration::from_millis(500), errors).await;
            }
            ended.send_replace(Some(said(status)));
        });
        Ok(Self { pid, leads, input: Some(input), exit })
    }
    /// Gives it a line; it may be gone already.
    pub fn send(&self, value: &Value) {
        if let Some(input) = &self.input {
            let _ = input.send(format!("{value}\n"));
        }
    }
    pub fn close_input(&mut self) {
        self.input = None;
    }
    /// How it ended, if it does within a while.
    pub async fn exited(&self, within: Duration) -> Option<String> {
        let mut exit = self.exit.clone();
        let ended = tokio::time::timeout(within, exit.wait_for(Option::is_some)).await;
        ended.ok()?.ok()?.clone()
    }
    /// Has how it ended, once it has.
    pub fn exit(&self) -> watch::Receiver<Option<String>> {
        self.exit.clone()
    }
    pub fn kill(&self, with: i32) {
        let Some(pid) = self.pid else { return };
        if self.leads {
            signal_group(pid, with);
        } else if self.exit.borrow().is_none() {
            signal(pid, with);
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.kill(libc::SIGKILL);
    }
}

/// The last lines of an agent's errors.
#[derive(Clone, Default)]
pub struct Tail(Arc<Mutex<Vec<String>>>);
impl Tail {
    pub fn add(&self, line: &str) {
        let mut all = held(&self.0);
        if all.len() == 20 {
            all.remove(0);
        }
        all.push(line.to_owned());
    }
    pub fn text(&self) -> String {
        held(&self.0).join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_is_given_its_prompt_and_then_more() {
        let given = concat!(
            r#"{"type":"user","uuid":"p1","message":{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}}"#,
            "\nnonsense\n",
            r#"{"type":"control_request","request":{"subtype":"interrupt"}}"#,
            "\n",
            r#"{"type":"codex_response","id":3,"error":{"message":"no"}}"#,
        );
        let (prompt, mut inputs) = read_input(given.as_bytes(), true).await.unwrap();
        assert_eq!((prompt.as_str(), inputs.recv().await), ("a\n\nb", Some(Input::Interrupt)));
        assert_eq!(inputs.recv().await, Some(Input::Response { id: json!(3), result: Value::Null, error: json!({"message": "no"}) }));
        assert_eq!(inputs.recv().await, None);
        assert_eq!(read_input("all\nof it".as_bytes(), false).await.unwrap().0, "all\nof it");
        assert!(read_input("{}".as_bytes(), true).await.unwrap_err().contains("didn't start with the prompt"));
    }

    #[tokio::test]
    async fn a_process_is_spoken_with_in_lines() {
        let (send, mut lines) = mpsc::unbounded_channel();
        let mut command = Command::new("sh");
        command.args(["-c", "read x; echo \"got $x\"; exit 3"]);
        let process = Process::start(command, false, Box::new(move |l| drop(send.send(l))), None).unwrap();
        process.send(&json!([1]));
        assert_eq!(lines.recv().await.as_deref(), Some("got [1]"));
        assert_eq!(process.exited(Duration::from_secs(20)).await.as_deref(), Some("exit status: 3"));
    }
}
