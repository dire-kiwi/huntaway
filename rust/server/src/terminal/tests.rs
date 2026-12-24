use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use tokio_stream::wrappers::UnboundedReceiverStream;

use super::*;
use crate::testing::{Board, board_with};

/// A board whose tmux goes with it.
struct Own(Board);
impl std::ops::Deref for Own {
    type Target = Board;
    fn deref(&self) -> &Board {
        &self.0
    }
}
impl Drop for Own {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux").args(["-S", &tmux::socket(&self.0), "kill-server"]).output();
    }
}
async fn terminals() -> Option<Own> {
    let path = std::env::var("PATH").unwrap_or_default();
    if !crate::platform::proc::on_path(&path, "tmux") {
        return None;
    }
    let b = board_with(|c| c.path = path).await;
    b.thread("t");
    Some(Own(b))
}
struct Client {
    to: UnboundedSender<Message>,
    from: UnboundedReceiver<Message>,
    serving: JoinHandle<()>,
}
impl Client {
    async fn of(b: &Own, tool: Option<&str>) -> Self {
        let ticket = open(b, "t", tool).unwrap();
        let ticket = held(&b.terminals.tickets).remove(&ticket).unwrap();
        let ((to, input), (output, from)) = (unbounded_channel(), unbounded_channel());
        let app = (***b).clone();
        let serving = tokio::spawn(async move {
            let task = app.read(|t| repo::need(t, "t")).unwrap();
            let output = futures_util::sink::unfold(output, async |output: UnboundedSender<Message>, m| output.send(m).map(|()| output));
            let (output, input) = (Box::pin(output), UnboundedReceiverStream::new(input));
            serve(&app, &task, ticket.tool.as_ref(), Size { cols: 200, rows: 30 }, output, input).await;
        });
        let mut me = Self { to, from, serving };
        assert_eq!(me.from.recv().await.unwrap().to_text().unwrap(), "{\"type\":\"ready\"}");
        me
    }
    fn types(&self, text: &str) {
        self.to.send(Message::Binary(text.to_owned().into())).unwrap();
    }
    async fn until(&mut self, wanted: &str) {
        let mut seen = String::new();
        while !seen.contains(wanted) {
            match self.from.recv().await {
                Some(Message::Binary(bytes)) => seen += &String::from_utf8_lossy(&bytes),
                other => panic!("{other:?} after {seen}"),
            }
        }
    }
    async fn closed(&mut self) -> CloseFrame {
        loop {
            if let Message::Close(Some(frame)) = self.from.recv().await.expect("a close") {
                return frame;
            }
        }
    }
}

#[tokio::test]
async fn a_tasks_shell_is_kept_until_it_is_ended() {
    let Some(b) = terminals().await else { return };
    assert!(!status(&b, "t", None).await.unwrap().running);
    let mut c = Client::of(&b, None).await;
    c.types("echo \"OK:$TMPDIR:$COLORTERM:$TMUX_PANE\"\r");
    let task = b.read(|t| repo::need(t, "t")).unwrap();
    c.until(&format!("OK:{}:truecolor:%", tmp::dir(&b, &task))).await;
    assert!(status(&b, "t", None).await.unwrap().running);
    // It goes on without its client, and is there for the next.
    drop(c.to);
    c.serving.await.unwrap();
    let mut c = Client::of(&b, None).await;
    c.until("truecolor").await;
    kill(&b, "t", None).await.unwrap();
    let last = c.closed().await;
    assert_eq!((last.code, last.reason.as_str()), (1000, "Session ended"));
    assert!(!status(&b, "t", None).await.unwrap().running);
}

#[tokio::test]
async fn a_tool_runs_in_a_session_of_its_own() {
    let Some(b) = terminals().await else { return };
    let tools = json!({"terminal_tools": [{"id": "lg", "name": "lazy", "command": "printf 'TOOL-%s\\n' \"$IA_TOOL_NAME\"; exec cat"}]});
    host::update(&b, &serde_json::from_value(tools).unwrap()).unwrap();
    let (mut tool, mut shell) = (Client::of(&b, Some("lg")).await, Client::of(&b, None).await);
    tool.until("TOOL-lazy").await;
    assert_eq!(status(&b, "t", Some("lg")).await.unwrap().tool.unwrap().name, "lazy");
    assert_eq!(open(&b, "t", Some("no")).unwrap_err().text(), "terminal tool no not found");
    assert_eq!(open(&b, "gone", None).unwrap_err().text(), "task gone not found");
    tmux::run(&b, ["new-session", "-d", "-s", "ia-gone", "--", "/bin/sh", "-c", "exec cat"].map(str::to_owned)).await.unwrap();
    reap(&b).await.unwrap();
    let mut names: Vec<String> = tmux::sessions(&b).await.into_iter().map(|s| s.0).collect();
    names.sort();
    assert_eq!(names, ["ia-t", "ia-t~lg"]);
    kill_all(&b, "t").await;
    assert_eq!((tool.closed().await.code, shell.closed().await.code), (1000, 1000));
    assert!(tmux::sessions(&b).await.is_empty());
}

#[test]
fn sizes_and_names() {
    assert_eq!((size_of(Some(&"1".into()), 80), size_of(Some(&"120".into()), 80), size_of(None, 24)), (80, 120, 24));
    assert_eq!((resized(5000, 30), resized(1, 30), resized(80, -4)), (Some((1000, 30)), None, None));
    assert_eq!(tmux::of("ia-a~b"), Some(("a", Some("b"))));
    assert_eq!((tmux::of("ia-a"), tmux::of("ia-"), tmux::of("x")), (Some(("a", None)), None, None));
}
