//! A call someone waits on: whether it runs and why the last one failed (`useMutation` in apps/web/src/state).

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

    pub fn begin(&mut self) {
        self.running += 1;
        self.error = None;
    }

    /// One of its calls was answered, `why` it was refused if it was.
    pub fn end(&mut self, why: Option<String>) {
        self.running = self.running.saturating_sub(1);
        self.error = why;
    }
}

/// Calls `method` on `host` for the action at `at`; `then` runs with what it answered, or nothing when it was refused.
pub fn run(
    s: &mut State,
    host: &str,
    method: &str,
    payload: Value,
    at: impl for<'a> Fn(&'a mut State) -> &'a mut Action + 'static,
    then: impl FnOnce(&mut State, Option<Value>, &mut rune::Tx) + 'static,
) {
    let Some(client) = s.client.clone() else { return };
    at(s).begin();
    s.when(client.call(host, method, payload), move |s, answer, tx| {
        let (answer, why) = answer.map_or_else(|why| (None, Some(why.text)), |answer| (Some(answer), None));
        at(s).end(why);
        then(s, answer, tx);
    });
}
