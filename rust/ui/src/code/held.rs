//! A query a view holds (`useAtomValue(query(…))`): read while the view has it, the view drawn again as it changes,
//! and its answer decoded once per answer and kept while the same (useGitStatus.ts's `useKept`), so what's derived
//! from it (a diff's files, a file's highlighted lines) stays as it was.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use gpui::Context;
use huntaway_client::Client;
use huntaway_client::query::{Query, QueryOptions, QueryState};
use huntaway_widgets::loading::Loaded;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub struct Held<T> {
    query: Query,
    kept: RefCell<Kept<T>>,
    _watch: gpui::Task<()>,
}

struct Kept<T> {
    version: u64,
    raw: Option<Value>,
    value: Option<Rc<T>>,
    error: Option<String>,
}

/// Read again every few seconds (an agent may be changing the files) and when the window comes back.
pub fn polled(every: u64) -> QueryOptions {
    QueryOptions {
        refresh: Some(Duration::from_secs(every)),
        focus: true,
    }
}

impl<T: DeserializeOwned + 'static> Held<T> {
    /// `method` with `payload` on `host`, for the view of `cx`.
    pub fn new<V: 'static>(
        client: &Client,
        host: &str,
        method: &str,
        payload: Value,
        options: QueryOptions,
        cx: &mut Context<V>,
    ) -> Self {
        let query = client.query(host, method, payload, options);
        let state = query.state.clone();
        let watch = cx.spawn(async move |this, cx| {
            let mut changes = state.changes();
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        Held {
            query,
            kept: RefCell::new(Kept {
                version: u64::MAX,
                raw: None,
                value: None,
                error: None,
            }),
            _watch: watch,
        }
    }

    fn refresh(&self) {
        let version = self.query.state.version();
        let mut k = self.kept.borrow_mut();
        if k.version == version {
            return;
        }
        k.version = version;
        let QueryState { value, .. } = self.query.state.get();
        match value {
            None => {}
            Some(Ok(raw)) => {
                k.error = None;
                if k.raw.as_ref() != Some(&raw) {
                    match serde_json::from_value::<T>(raw.clone()) {
                        Ok(v) => {
                            k.value = Some(Rc::new(v));
                            k.raw = Some(raw);
                        }
                        Err(e) => k.error = Some(format!("The answer didn't read: {e}")),
                    }
                }
            }
            Some(Err(e)) => {
                k.error = Some(
                    crate::task::model::error_text(&e)
                        .unwrap_or_else(|| "It was interrupted.".into()),
                )
            }
        }
    }

    /// It is being read (again) now.
    pub fn waiting(&self) -> bool {
        self.query.state.with(|s| s.waiting)
    }

    /// The last answer (kept while a read fails), if one has come.
    pub fn value(&self) -> Option<Rc<T>> {
        self.refresh();
        self.kept.borrow().value.clone()
    }

    /// As `Loading` shows it: the spinner, the error, or the answer.
    pub fn loaded(&self) -> Loaded<Rc<T>> {
        self.refresh();
        let k = self.kept.borrow();
        match (&k.error, &k.value) {
            (Some(e), _) => Loaded::Failed(e.clone()),
            (None, Some(v)) => Loaded::Done(v.clone()),
            (None, None) => Loaded::Waiting,
        }
    }
}
