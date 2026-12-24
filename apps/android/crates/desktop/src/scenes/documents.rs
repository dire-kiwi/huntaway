//! What a task's agent made to be read.

use serde_json::{Value, json};

use super::{STUDIO, TASK, ago, change, opened};
use crate::state::State;

const PLAN: &str = r#"<h1>Port the board to Rune</h1>
<ia-lede>The board and a task's thread come first: <b>columns, cards and what an agent writes</b>. The rest follows, one area at a time.</ia-lede>
<ia-callout kind="decision" title="Beside the web board"><p>Both speak the same RPC, so <code>apps/web</code> stays as it is.</p></ia-callout>
<h2>Which way</h2>
<ia-cards>
  <ia-card kind="chosen"><h3>One crate for each app</h3><ul class="pros"><li>Small builds</li><li>Each has its own look</li></ul></ia-card>
  <ia-card kind="rejected"><h3>One app for both</h3><ul class="cons"><li>A phone's screens on a desktop</li></ul></ia-card>
</ia-cards>
<ia-diagram><pre>flowchart LR
  A[Desktop app] --&gt; B[huntaway-client]
  P[Phone app] --&gt; B
  B --&gt; C[(Board)]</pre></ia-diagram>
<h2>Steps</h2>
<ia-steps>
  <ia-step size="S"><h3>Draw the columns</h3><p>With the cards of the web board.</p></ia-step>
  <ia-step size="M"><h3>Draw a thread</h3><p>Its tools, its requests and its composer.</p></ia-step>
</ia-steps>
<table><tr><th>Part</th><th>State</th></tr><tr><td>Board</td><td>done</td></tr><tr><td>Thread</td><td>next</td></tr></table>
<details><summary>What Rune lacks</summary><p>A web view, for one.</p></details>
<ia-callout kind="risk" title="Pre-release"><p>Rune changes between revisions.</p></ia-callout>
<ia-question title="Which computers first?" type="checkbox"><option checked>Linux</option><option>macOS</option></ia-question>"#;

const ARTIFACT: &str = "<!doctype html><html><head><title>Costs</title><style>body{background:#fff}</style></head><body><h1>What the runs cost</h1>\
<p>Of the <b>214</b> runs this week, <i>eleven</i> cost more than a dollar.</p><canvas id=c></canvas><ul><li>Reviews: 41%</li><li>Ports: 38%</li></ul></body></html>";

const DIAGRAM: &str = "sequenceDiagram\n  participant A as App\n  participant S as Server\n  A->>S: rpc.call\n  S-->>A: answer\n  S-->>A: events";

/// The open task with the document called `label`, in three versions of which `version` was picked.
fn made(s: &mut State, label: &str, content: Option<&str>, version: Option<u64>) {
    opened(s, |_| {});
    let labels = vec![label.to_owned()];
    change(s, TASK, |t| {
        t.running = false;
        t.labels = labels;
        t.document_at = Some(ago(4));
        t.status = huntaway_client::model::Status::InReview;
    });
    let mut asked = json!({ "id": TASK, "label": label });
    let versions = |n: u64| -> Vec<Value> {
        (1..=n).map(|v| json!({ "version": v, "open": false, "created_at": ago(90), "updated_at": ago(64 - 20 * v as i64), "size": 2000 })).collect()
    };
    let file = if label == "diagram" { "diagram.mmd".into() } else { format!("{label}.html") };
    let count = if content.is_some() { 3 } else { 0 };
    let answer = |version: u64| json!({ "label": label, "file": file, "versions": versions(count), "version": content.map(|_| version), "content": content });
    s.reads.put(STUDIO, "tasks.document", asked.clone(), answer(3));
    if let Some(version) = version {
        asked["version"] = version.into();
        s.reads.put(STUDIO, "tasks.document", asked, answer(version));
    }
}

pub(super) fn plan(s: &mut State) {
    made(s, "plan", Some(PLAN), None);
}

pub(super) fn artifact(s: &mut State) {
    made(s, "artifact", Some(ARTIFACT), None);
}

pub(super) fn diagram(s: &mut State) {
    made(s, "diagram", Some(DIAGRAM), None);
}

pub(super) fn diagram_odd(s: &mut State) {
    made(s, "diagram", Some("nonsense\n  a --> b"), None);
}

pub(super) fn none(s: &mut State) {
    made(s, "plan", None, None);
}

/// A version of a plan, by its number, for a test.
#[cfg(test)]
pub(crate) fn plan_version(s: &mut State, version: u64) {
    made(s, "plan", Some(PLAN), Some(version));
}
