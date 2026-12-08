//! HE-34: the plugins' panels for a task (details/PluginSections.tsx), from its host: each plugin's page for the task
//! (`plugins.page`, its `task` slot) in a section of the plugin's name; one with nothing to show is left out.

use gpui::{AnyElement, App, Context, Entity, IntoElement, Window};
use huntaway_client::Client;
use huntaway_client::board::HostItem;
use huntaway_client::query::{Query, QueryOptions};
use huntaway_protocol::domain::Task;
use serde_json::{Value, json};

use super::TaskView;
use super::section::section;

/// A read of the task's host, which draws the view again when it's answered.
struct Read {
    query: Query,
    _watch: gpui::Task<()>,
}

impl Read {
    fn keyed(
        client: &Client,
        host: &str,
        method: &'static str,
        payload: Value,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let key = gpui::SharedString::from(format!("{host}:{method}:{payload}"));
        window.use_keyed_state(key, cx, |_, cx| {
            let query = client.query(host, method, payload, QueryOptions::default());
            let state = query.state.clone();
            let watch = cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
                use futures::StreamExt;
                let mut changes = state.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            });
            Self {
                query,
                _watch: watch,
            }
        })
    }

    fn value(&self) -> Option<Value> {
        self.query.state.get().value.and_then(Result::ok)
    }
}

/// The plugins of `list` with a panel for tasks that run, each with its name.
fn with_panels(list: &Value) -> Vec<(String, String)> {
    let plugins = list.as_array().map(Vec::as_slice).unwrap_or_default();
    plugins
        .iter()
        .filter(|p| p["task"] == true && p["error"].is_null())
        .filter_map(|p| {
            let id = p["id"].as_str()?;
            Some((id.to_owned(), p["name"].as_str().unwrap_or(id).to_owned()))
        })
        .collect()
}

impl TaskView {
    pub(super) fn plugin_sections(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Nothing can draw one natively.
        if !crate::plugins::available(cx) {
            return vec![];
        }
        let host = task.host_id.to_string();
        let client = self.client.clone();
        let list = Read::keyed(&client, &host, "plugins.list", Value::Null, window, cx);
        let plugins = list.read(cx).value();
        let mut out = vec![];
        for (plugin, name) in with_panels(&plugins.unwrap_or_default()) {
            let payload = json!({
                "plugin": plugin, "slot": "task", "path": "", "query": {}, "task_id": task.id,
            });
            let page = Read::keyed(&client, &host, "plugins.page", payload, window, cx);
            let Some(page) = page.read(cx).value() else {
                continue;
            };
            if page["type"] != "html" || page["empty"] == true {
                continue;
            }
            let frame = self.plugin_frames.frame(
                format!("task/{host}/{}/{plugin}", task.id),
                crate::plugins::FrameContext {
                    host: host.clone(),
                    plugin: plugin.clone(),
                    slot: "task",
                    path: String::new(),
                    task_id: Some(task.id.clone()),
                },
                page["html"].as_str().unwrap_or_default(),
                page["title"].as_str().unwrap_or(&plugin),
                false,
                cx,
            );
            out.push(section(&name, None, Some(frame)).into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_running_plugins_with_a_panel_have_one() {
        let list = json!([
            { "id": "docs", "name": "Docs", "task": true, "error": null },
            { "id": "usage", "name": "Usage", "task": false, "error": null },
            { "id": "broken", "name": "Broken", "task": true, "error": "it didn't start" },
        ]);
        assert_eq!(with_panels(&list), [("docs".to_owned(), "Docs".to_owned())]);
        assert!(with_panels(&Value::Null).is_empty());
    }
}
