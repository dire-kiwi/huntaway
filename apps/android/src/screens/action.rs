//! A call someone waits on: whether it runs and why the last one failed (`useAction` in apps/mobile/src/state/core.ts).

use serde_json::Value;

use crate::state::State;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Action {
    running: u32,
    pub error: Option<String>,
}

impl Action {
    pub fn busy(&self) -> bool {
        self.running > 0
    }
}

/// Calls `method` on `host` for the action at `at`; `then` runs with what it answered.
pub fn run(
    s: &mut State,
    host: &str,
    method: &str,
    payload: Value,
    at: impl for<'a> Fn(&'a mut State) -> &'a mut Action + 'static,
    then: impl FnOnce(&mut State, bool, &mut rune::Tx) + 'static,
) {
    let Some(client) = s.client.clone() else { return };
    let action = at(s);
    action.running += 1;
    action.error = None;
    s.when(client.call(host, method, payload), move |s, answer, tx| {
        let ok = answer.is_ok();
        let action = at(s);
        action.running = action.running.saturating_sub(1);
        if let Err(e) = answer {
            action.error = Some(e.text);
        }
        then(s, ok, tx);
    });
}
