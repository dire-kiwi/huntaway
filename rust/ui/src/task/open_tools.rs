//! The terminal tools (lazygit, an editor…) this page has open, per task (terminalTools.ts). Each is a tmux session on
//! the task's host that lasts as long as a board keeps it open: while the app is open every one is renewed every so
//! often ([`start`]), and the host ends those nobody renews or is attached to. The list is kept for the browser's tab
//! (its `sessionStorage`, under the React app's key), so a reload doesn't close them.

use std::time::Duration;

use gpui::{App, Context};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::storage::{OpenTool, Store, open_tools};
use huntaway_protocol::contracts::TerminalTool;
use huntaway_protocol::domain::Task;
use serde_json::json;

use super::{Frame, TaskView, terminal};

/// How often the open tools' sessions are renewed (`KEEPALIVE`).
const KEEPALIVE: Duration = Duration::from_secs(30);

fn open(store: &Store, tool: OpenTool) {
    let mut all = open_tools().get(store);
    if !all.contains(&tool) {
        all.push(tool);
        open_tools().set(store, &all);
    }
}

fn close(store: &Store, tool: &OpenTool) {
    let mut all = open_tools().get(store);
    all.retain(|t| t != tool);
    open_tools().set(store, &all);
}

/// Renews every open tool's session once the host takes the page's token, and every [`KEEPALIVE`] after
/// (`startToolKeepalive`).
pub fn start(client: &Client, session: Store, cx: &mut App) {
    let client = client.clone();
    cx.spawn(async move |cx| {
        client
            .board()
            .wait_until(|b| (b.authed == Some(true)).then_some(()))
            .await;
        loop {
            futures::future::join_all(open_tools().get(&session).into_iter().map(|t| {
                client.call(
                    &t.host_id,
                    "terminal.keepalive",
                    json!({ "task_id": t.task_id, "tool": t.tool_id }),
                )
            }))
            .await;
            cx.background_executor().timer(KEEPALIVE).await;
        }
    })
    .detach();
}

impl TaskView {
    /// The ids of the tools open for `task`.
    pub(super) fn tools_open(&self, task: &HostItem<Task>, cx: &App) -> Vec<String> {
        crate::app::page_session(cx)
            .map(|s| open_tools().get(&s))
            .unwrap_or_default()
            .into_iter()
            .filter(|t| *t.host_id == *task.host_id && t.task_id == task.id)
            .map(|t| t.tool_id)
            .collect()
    }

    pub(super) fn show_tool(&mut self, tool: TerminalTool, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        if let (Some(task), Some(session)) = (self.task(&board), crate::app::page_session(cx)) {
            open(&session, of(&task.host_id, &task.id, &tool.id));
        }
        self.select_tab(terminal::tool_tab(&tool.id), cx);
    }

    /// Ends a tool's session and closes its tab.
    pub(super) fn end_tool(
        &mut self,
        host: &str,
        task_id: &str,
        tool: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = crate::app::page_session(cx) {
            close(&session, &of(host, task_id, tool));
        }
        let tab = terminal::tool_tab(tool);
        let pane_key = format!("{host}:{task_id}:{tab}");
        self.terminals.retain(|(k, _)| *k != pane_key);
        if self.picked == tab {
            self.picked = "thread".into();
        }
        let call = self.client.mutate(
            host,
            "terminal.kill",
            json!({ "task_id": task_id, "tool": tool }),
        );
        cx.spawn(async move |_, _| {
            let _ = call.await;
        })
        .detach();
        cx.notify();
    }

    /// A tool taken out of the host's settings: ends what's left of it. Only against the host's own current list, which
    /// the board has while the host is connected (a disconnected host's tools aren't gone).
    pub(super) fn end_gone_tools(&mut self, f: &Frame, cx: &mut Context<Self>) {
        let host = &f.task.host_id;
        if !f.board.hosts.iter().any(|h| *h.id == **host && h.connected)
            || !f.board.host_settings.contains_key(&**host)
        {
            return;
        }
        let tools = self.host_tools(f);
        for id in self.tools_open(&f.task, cx) {
            if !tools.iter().any(|t| t.id == id) {
                self.end_tool(host, &f.task.id, &id, cx);
            }
        }
    }
}

fn of(host: &str, task: &str, tool: &str) -> OpenTool {
    OpenTool {
        host_id: host.to_owned(),
        task_id: task.to_owned(),
        tool_id: tool.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_tools_are_kept_as_the_react_app_keeps_them() {
        let s = Store::memory();
        open(&s, of("h", "t", "lg"));
        open(&s, of("h", "t", "lg"));
        open(&s, of("h", "u", "vi"));
        assert_eq!(
            s.raw("ia.openTools").as_deref(),
            Some(
                r#"[{"hostId":"h","taskId":"t","toolId":"lg"},{"hostId":"h","taskId":"u","toolId":"vi"}]"#
            )
        );
        close(&s, &of("h", "t", "lg"));
        assert_eq!(open_tools().get(&s), [of("h", "u", "vi")]);
        s.set_raw("ia.openTools", Some("nope"));
        assert!(open_tools().get(&s).is_empty());
    }
}
