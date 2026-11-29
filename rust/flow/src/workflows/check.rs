//! Checking a workflow that's given (apps/server/src/workflows/check.ts): its name and its graph, against the
//! project's agent configs, tidied (blank settings dropped, positions that aren't numbers put at 0). Pure: a failure is
//! the reason, which the caller gives as `Invalid`.

use std::collections::{HashMap, HashSet};

use huntaway_prompts::js::{is_space as is_js_whitespace, trim as js_trim};
use huntaway_protocol::contracts::{
    DocumentLabel, Effort, Status, WorkflowDoneWhen, WorkflowEdge, WorkflowGraph, WorkflowJoin,
    WorkflowNode,
};
use huntaway_protocol::contracts::{MAX_JOIN, WORKFLOW_MAX_WEIGHT, WORKFLOW_PATHS};
use huntaway_protocol::domain::workflow::{
    template_inputs, workflow_data_inputs, workflow_data_outputs,
};

use super::graph::{
    MAX_AGENTS, MAX_NODES, MAX_ROUNDS, MAX_TEXT, after_merge, agent_works, flow_edges, graph_node,
    is_data, ports, status_label,
};

/// Most skills an agent step can be asked to use.
pub const MAX_SKILLS: usize = 10;

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// Whether an agent step's model is a model's name, given to the agent's command line as it is: not an option.
pub fn model_ok(m: &str) -> bool {
    chars(m) <= 100
        && !m.starts_with('-')
        && !m.chars().any(|c| is_js_whitespace(c) || c.is_control())
}

/// `s`, cut to at most `max` bytes of UTF-8 between characters.
pub fn cut_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    for ch in s.chars() {
        if out.len() + ch.len_utf8() > max {
            break;
        }
        out.push(ch);
    }
    out
}

/// A skill's name as a step keeps it: trimmed, without a leading `/` or `$`.
pub fn skill_name(s: &str) -> String {
    js_trim(s).trim_start_matches(['/', '$']).to_owned()
}

/// A workflow's name, trimmed: 1 to 100 characters.
pub fn check_name(v: &str) -> Result<String, String> {
    let n = js_trim(v);
    if !n.is_empty() && chars(n) <= 100 {
        Ok(n.to_owned())
    } else {
        Err("name must be 1 to 100 characters".into())
    }
}

const TASK_TYPES: &[&str] = &["scratch"];
const SWITCH_CHECKS: &[&str] = &["has_pr", "task_type", "label"];

fn trimmed(v: Option<&str>) -> Option<String> {
    v.map(js_trim).filter(|t| !t.is_empty()).map(str::to_owned)
}

fn labels() -> Vec<&'static str> {
    DocumentLabel::ALL.iter().map(|l| l.as_str()).collect()
}

/// What a node's check needs as its value: a task type or a label; None for a check that takes none.
fn check_value(
    what: &str,
    id: &str,
    check: &str,
    value: Option<&str>,
) -> Result<Option<String>, String> {
    let v = trimmed(value);
    match check {
        "task_type" => {
            if v.as_deref() == Some("code") || v.as_deref().is_some_and(|v| TASK_TYPES.contains(&v))
            {
                Ok(v)
            } else {
                Err(format!(
                    "{what} {id} needs a task type: code or {}",
                    TASK_TYPES.join(", ")
                ))
            }
        }
        "label" => {
            if v.as_deref().is_some_and(|v| labels().contains(&v)) {
                Ok(v)
            } else {
                Err(format!(
                    "{what} {id} needs a label: {}",
                    labels().join(", ")
                ))
            }
        }
        _ => Ok(None),
    }
}

struct Place {
    id: String,
    x: f64,
    y: f64,
    join: Option<WorkflowJoin>,
    label: Option<String>,
}

fn place_of(n: &WorkflowNode) -> (f64, f64, Option<WorkflowJoin>, Option<String>) {
    macro_rules! p {
        ($x:expr) => {
            ($x.x, $x.y, $x.join, $x.label.clone())
        };
    }
    match n {
        WorkflowNode::Trigger(x) => p!(x),
        WorkflowNode::Column(x) => p!(x),
        WorkflowNode::Condition(x) => p!(x),
        WorkflowNode::Agent(x) => p!(x),
        WorkflowNode::Split(x) => p!(x),
        WorkflowNode::SendToTask(x) => p!(x),
        WorkflowNode::OpenPr(x) => p!(x),
        WorkflowNode::Text(x) => p!(x),
        WorkflowNode::Task(x) => p!(x),
        WorkflowNode::ProjectPrompt(x) => p!(x),
        WorkflowNode::Compose(x) => p!(x),
        WorkflowNode::Join(x) => p!(x),
        WorkflowNode::Switch(x) => p!(x),
    }
}

/// The node with its id, position, join and label set.
fn placed(mut n: WorkflowNode, p: Place) -> WorkflowNode {
    macro_rules! set {
        ($x:expr) => {{
            $x.id = p.id;
            $x.x = p.x;
            $x.y = p.y;
            $x.join = p.join;
            $x.label = p.label;
        }};
    }
    match &mut n {
        WorkflowNode::Trigger(x) => set!(x),
        WorkflowNode::Column(x) => set!(x),
        WorkflowNode::Condition(x) => set!(x),
        WorkflowNode::Agent(x) => set!(x),
        WorkflowNode::Split(x) => set!(x),
        WorkflowNode::SendToTask(x) => set!(x),
        WorkflowNode::OpenPr(x) => set!(x),
        WorkflowNode::Text(x) => set!(x),
        WorkflowNode::Task(x) => set!(x),
        WorkflowNode::ProjectPrompt(x) => set!(x),
        WorkflowNode::Compose(x) => set!(x),
        WorkflowNode::Join(x) => set!(x),
        WorkflowNode::Switch(x) => set!(x),
    }
    n
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// What a node is when tidied, or why it's refused. `g` is the graph it's in (for its wires).
fn check_node(
    n: &WorkflowNode,
    g: &WorkflowGraph,
    configs: &[String],
) -> Result<WorkflowNode, String> {
    let id = js_trim(n.id()).to_owned();
    if !id_ok(&id) {
        return Err(format!(
            "node id \"{id}\" must be 1 to 40 letters, digits, - or _"
        ));
    }
    let (x0, y0, join, label0) = place_of(n);
    let finite = x0.is_finite() && y0.is_finite();
    let (x, y) = if finite { (x0, y0) } else { (0.0, 0.0) };
    // Only a data node has a label of its own: a step's name says what it is.
    let label = if is_data(n) {
        trimmed(label0.as_deref())
    } else {
        None
    };
    if label.as_deref().is_some_and(|l| chars(l) > 60) {
        return Err(format!("value {id}'s name is longer than 60 characters"));
    }
    let place = Place {
        id: id.clone(),
        x,
        y,
        join: (join == Some(WorkflowJoin::All)).then_some(WorkflowJoin::All),
        label,
    };
    let out = match n {
        WorkflowNode::Trigger(t) => WorkflowNode::Trigger(t.clone()),
        WorkflowNode::Column(c) => {
            let status = c.status;
            if status == Status::Done && !js_trim(&c.prompt).is_empty() {
                return Err(format!(
                    "column {id} can't have a prompt: the agent has no work in Done"
                ));
            }
            if c.prompt.len() > MAX_TEXT {
                return Err(format!(
                    "column {id}'s prompt is longer than {MAX_TEXT} bytes"
                ));
            }
            if status == Status::NeedsAttention && !js_trim(&c.prompt).is_empty() {
                return Err(format!(
                    "column {id} can't have a prompt: in Needs attention the agent waits for the user"
                ));
            }
            let works = agent_works(n, g);
            let finish = c.done_when == Some(WorkflowDoneWhen::Finish);
            if works && status == Status::ReadyForMerge && finish {
                return Err(format!(
                    "column {id}'s work is done when the task is merged, not when the agent says so"
                ));
            }
            let rounds = if status == Status::InProgress {
                c.max_rounds
            } else {
                None
            };
            if let Some(r) = rounds
                && !(1..=MAX_ROUNDS).contains(&r)
            {
                return Err(format!(
                    "column {id} can give the agent its work 1 to {MAX_ROUNDS} times in a row"
                ));
            }
            let mut c = c.clone();
            c.done_when = (works && finish).then_some(WorkflowDoneWhen::Finish);
            c.max_rounds = rounds;
            WorkflowNode::Column(c)
        }
        WorkflowNode::Condition(c) => {
            let value = check_value("condition", &id, c.check.as_str(), c.value.as_deref())?;
            let mut c = c.clone();
            c.value = value;
            WorkflowNode::Condition(c)
        }
        WorkflowNode::Switch(c) => {
            if !SWITCH_CHECKS.contains(&c.check.as_str()) {
                return Err(format!("switch {id} checks {}", SWITCH_CHECKS.join(", ")));
            }
            let value = check_value("switch", &id, c.check.as_str(), c.value.as_deref())?;
            let mut c = c.clone();
            c.value = value;
            WorkflowNode::Switch(c)
        }
        WorkflowNode::Agent(a) => {
            let name = js_trim(&a.name).to_owned();
            if name.is_empty() || chars(&name) > 60 {
                return Err(format!(
                    "agent step {id} needs a name of 1 to 60 characters"
                ));
            }
            if a.prompt.len() > MAX_TEXT {
                return Err(format!(
                    "agent step {id}'s prompt is longer than {MAX_TEXT} bytes"
                ));
            }
            let config = trimmed(a.claude_config_id.as_deref());
            if let Some(c) = &config
                && !configs.contains(c)
            {
                return Err(format!(
                    "agent step {id}'s claude_config_id {c} isn't one of the project's (or profile's) agent configs"
                ));
            }
            let model = trimmed(a.model.as_deref());
            if model.as_deref().is_some_and(|m| !model_ok(m)) {
                return Err(format!(
                    "agent step {id}'s model must be a model's name of up to 100 characters, without spaces"
                ));
            }
            let effort = trimmed(a.effort.as_deref());
            let efforts: Vec<&str> = Effort::ALL.iter().map(|e| e.as_str()).collect();
            if effort.as_deref().is_some_and(|e| !efforts.contains(&e)) {
                return Err(format!(
                    "agent step {id}'s effort must be one of {}",
                    efforts.join(", ")
                ));
            }
            let skills: Vec<String> = a
                .skills
                .clone()
                .unwrap_or_default()
                .iter()
                .filter(|s| !js_trim(s).is_empty())
                .map(|s| skill_name(s))
                .collect();
            if skills.len() > MAX_SKILLS {
                return Err(format!("agent step {id} has more than {MAX_SKILLS} skills"));
            }
            let mut off: Vec<String> = vec![];
            for s in a.disabled_mcp_servers.clone().unwrap_or_default() {
                let t = js_trim(&s).to_owned();
                if !t.is_empty() && !off.contains(&t) {
                    off.push(t);
                }
            }
            if off.len() > 50 || off.iter().any(|s| chars(s) > 100) {
                return Err(format!(
                    "agent step {id} turns off more than 50 MCP servers, or one with a name over 100 characters"
                ));
            }
            let tab = trimmed(a.tab.as_deref());
            if tab.as_deref().is_some_and(|t| chars(t) > 30) {
                return Err(format!(
                    "agent step {id}'s tab name is longer than 30 characters"
                ));
            }
            let mut a = a.clone();
            a.name = name;
            a.claude_config_id = config;
            a.model = model;
            a.effort = effort;
            a.skills = (!skills.is_empty()).then_some(skills);
            a.disabled_mcp_servers = (!off.is_empty()).then_some(off);
            a.tab = tab;
            a.input_only = (a.input_only == Some(true)).then_some(true);
            a.keep_conversation = (a.keep_conversation == Some(true)).then_some(true);
            WorkflowNode::Agent(a)
        }
        WorkflowNode::Split(s) => {
            if s.weights.len() < 2 || s.weights.len() > WORKFLOW_PATHS.len() {
                return Err(format!(
                    "A/B test {id} has 2 to {} paths",
                    WORKFLOW_PATHS.len()
                ));
            }
            if s.weights
                .iter()
                .any(|w| !w.is_finite() || *w < 0.0 || *w > WORKFLOW_MAX_WEIGHT as f64)
            {
                return Err(format!(
                    "A/B test {id}'s weights must be 0 to {WORKFLOW_MAX_WEIGHT}"
                ));
            }
            if !s.weights.iter().any(|w| *w > 0.0) {
                return Err(format!("A/B test {id} needs a path with a weight above 0"));
            }
            let mut s = s.clone();
            s.each_run = (s.each_run == Some(true)).then_some(true);
            WorkflowNode::Split(s)
        }
        WorkflowNode::SendToTask(s) => {
            if s.message.len() > MAX_TEXT {
                return Err(format!(
                    "send step {id}'s message is longer than {MAX_TEXT} bytes"
                ));
            }
            if s.max_rounds < 0 || s.max_rounds > MAX_ROUNDS {
                return Err(format!(
                    "send step {id} can have at most {MAX_ROUNDS} rounds"
                ));
            }
            WorkflowNode::SendToTask(s.clone())
        }
        WorkflowNode::OpenPr(p) => {
            let title = js_trim(&p.title).to_owned();
            if title.len() > 1000 {
                return Err(format!(
                    "pull request step {id}'s title is longer than 1000 bytes"
                ));
            }
            if p.body.len() > MAX_TEXT {
                return Err(format!(
                    "pull request step {id}'s body is longer than {MAX_TEXT} bytes"
                ));
            }
            let mut p = p.clone();
            p.title = title;
            p.draft = (p.draft == Some(true)).then_some(true);
            WorkflowNode::OpenPr(p)
        }
        WorkflowNode::Text(t) => {
            if t.text.len() > MAX_TEXT {
                return Err(format!("text {id} is longer than {MAX_TEXT} bytes"));
            }
            WorkflowNode::Text(t.clone())
        }
        WorkflowNode::Task(t) => WorkflowNode::Task(t.clone()),
        WorkflowNode::ProjectPrompt(p) => WorkflowNode::ProjectPrompt(p.clone()),
        WorkflowNode::Compose(c) => {
            if c.template.len() > MAX_TEXT {
                return Err(format!(
                    "compose {id}'s template is longer than {MAX_TEXT} bytes"
                ));
            }
            if template_inputs(&c.template).len() > 20 {
                return Err(format!("compose {id} has more than 20 inputs"));
            }
            WorkflowNode::Compose(c.clone())
        }
        WorkflowNode::Join(j) => {
            if j.count < 1 || j.count > MAX_JOIN {
                return Err(format!("join {id} takes 1 to {MAX_JOIN} inputs"));
            }
            if chars(&j.separator) > 100 {
                return Err(format!(
                    "join {id}'s separator is longer than 100 characters"
                ));
            }
            WorkflowNode::Join(j.clone())
        }
    };
    Ok(placed(out, place))
}

/// The graph as given, checked against the project's agent configs (`configs`, their ids), and tidied.
pub fn check_graph(given: &WorkflowGraph, configs: &[String]) -> Result<WorkflowGraph, String> {
    if given.nodes.len() > MAX_NODES {
        return Err(format!("a workflow has at most {MAX_NODES} nodes"));
    }
    let edges_in: Vec<WorkflowEdge> = given
        .edges
        .iter()
        .map(|e| WorkflowEdge {
            from: js_trim(&e.from).to_owned(),
            to: js_trim(&e.to).to_owned(),
            ..e.clone()
        })
        .collect();
    let first = WorkflowGraph {
        nodes: given
            .nodes
            .iter()
            .map(|n| {
                let (x, y, join, label) = place_of(n);
                placed(
                    n.clone(),
                    Place {
                        id: js_trim(n.id()).to_owned(),
                        x,
                        y,
                        join,
                        label,
                    },
                )
            })
            .collect(),
        edges: edges_in.clone(),
    };
    let mut nodes: Vec<WorkflowNode> = vec![];
    let mut ids: HashSet<String> = HashSet::new();
    let mut columns: HashSet<Status> = HashSet::new();
    let (mut triggers, mut agents) = (0, 0);
    for raw in &first.nodes {
        let n = check_node(raw, &first, configs)?;
        if !ids.insert(n.id().to_owned()) {
            return Err(format!("two nodes have the id {}", n.id()));
        }
        match &n {
            WorkflowNode::Trigger(_) => triggers += 1,
            WorkflowNode::Agent(_) => agents += 1,
            WorkflowNode::Column(c) => {
                if !columns.insert(c.status) {
                    return Err(format!(
                        "two nodes are the column {}: a workflow has one node for each column",
                        status_label(c.status)
                    ));
                }
            }
            _ => {}
        }
        nodes.push(n);
    }
    if triggers > 1 {
        return Err("a workflow has one start for runs by hand at most".into());
    }
    if triggers == 0 && columns.is_empty() {
        return Err("a workflow needs a column node (or a start, to run it only by hand)".into());
    }
    if agents > MAX_AGENTS {
        return Err(format!("a workflow has at most {MAX_AGENTS} agent steps"));
    }
    let g = WorkflowGraph {
        nodes,
        edges: edges_in,
    };
    let mut seen: HashSet<String> = HashSet::new();
    let merged = after_merge(&g);
    for e in &g.edges {
        let Some(from) = graph_node(&g, &e.from) else {
            return Err(format!(
                "an edge comes from node {}, which isn't in the graph",
                e.from
            ));
        };
        let Some(to) = graph_node(&g, &e.to) else {
            return Err(format!(
                "an edge goes to node {}, which isn't in the graph",
                e.to
            ));
        };
        if let Some(input) = &e.input {
            let outs = workflow_data_outputs(from);
            if !outs.contains(&e.port.as_str()) {
                return Err(format!(
                    "node {} gives no value {} (it gives {})",
                    e.from,
                    e.port,
                    or_none(&outs.join(", "))
                ));
            }
            let ins = workflow_data_inputs(to);
            if !ins.contains(input) {
                return Err(format!(
                    "node {} has no input {} (it has {})",
                    e.to,
                    input,
                    or_none(&ins.join(", "))
                ));
            }
            if !seen.insert(format!("{}\u{0}{}", e.to, input)) {
                return Err(format!(
                    "node {}'s input {} has two wires into it",
                    e.to, input
                ));
            }
            continue;
        }
        let out: &[&str] = if is_data(from) { &[] } else { ports(from) };
        if !out.contains(&e.port.as_str()) {
            let has = out.join(", ");
            return Err(format!(
                "node {} has no port {} (it has {})",
                e.from,
                e.port,
                if has.is_empty() {
                    "none: it gives values".to_owned()
                } else {
                    has
                }
            ));
        }
        if matches!(to, WorkflowNode::Trigger(_)) {
            return Err("no edge can go into the start".into());
        }
        if is_data(to) {
            return Err(format!(
                "node {} gives values, so no run goes into it: wire a value into one of its inputs instead",
                e.to
            ));
        }
        if let WorkflowNode::Column(c) = to
            && c.status == Status::Done
            && !merged.contains(&e.from)
        {
            return Err("only Ready for merge's done (and the steps after it) can go into Done: a task is done once it's merged".into());
        }
        if !seen.insert(format!("{}\u{0}{}\u{0}{}\u{0}", e.from, e.port, e.to)) {
            return Err(format!(
                "the edge from {}.{} to {} is there twice",
                e.from, e.port, e.to
            ));
        }
    }
    if let Some(l) = cycle(&g) {
        return Err(format!(
            "the graph goes round in a loop through {l}: a run goes forward from where it starts (go round again through a column, or by sending to the task's agent)"
        ));
    }
    if let Some(d) = data_cycle(&g) {
        return Err(format!(
            "values go round in a loop through {d}: a data node can't take its own value"
        ));
    }
    Ok(g)
}

fn or_none(s: &str) -> String {
    if s.is_empty() {
        "none".into()
    } else {
        s.to_owned()
    }
}

/// JavaScript's default sort of strings (UTF-16 code units).
fn js_sort(v: &mut [String]) {
    v.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// A data node whose value depends on itself through data wires, if any.
pub fn data_cycle(g: &WorkflowGraph) -> Option<String> {
    let data: HashSet<&str> = g
        .nodes
        .iter()
        .filter(|n| is_data(n))
        .map(|n| n.id())
        .collect();
    let wires: Vec<&WorkflowEdge> = g
        .edges
        .iter()
        .filter(|e| {
            e.input.is_some() && data.contains(e.from.as_str()) && data.contains(e.to.as_str())
        })
        .collect();
    let mut state: HashMap<String, u8> = HashMap::new();
    fn visit(id: &str, wires: &[&WorkflowEdge], state: &mut HashMap<String, u8>) -> Option<String> {
        match state.get(id) {
            Some(2) => return None,
            Some(1) => return Some(id.to_owned()),
            _ => {}
        }
        state.insert(id.to_owned(), 1);
        for e in wires {
            if e.from != id {
                continue;
            }
            if let Some(c) = visit(&e.to, wires, state) {
                return Some(c);
            }
        }
        state.insert(id.to_owned(), 2);
        None
    }
    let mut ids: Vec<String> = data.iter().map(|s| (*s).to_owned()).collect();
    js_sort(&mut ids);
    for id in ids {
        if let Some(c) = visit(&id, &wires, &mut state) {
            return Some(c);
        }
    }
    None
}

/// A node on a cycle, if the graph has one. A path into a column ends there, so a cycle through a column is no loop.
pub fn cycle(g: &WorkflowGraph) -> Option<String> {
    let edges: Vec<&WorkflowEdge> = flow_edges(g)
        .into_iter()
        .filter(|e| !matches!(graph_node(g, &e.to), Some(WorkflowNode::Column(_))))
        .collect();
    // A Map keeps its first insertion's place; ids are unique once checked.
    let mut order: Vec<String> = vec![];
    let mut indegree: HashMap<String, i64> = HashMap::new();
    for n in &g.nodes {
        if !indegree.contains_key(n.id()) {
            order.push(n.id().to_owned());
        }
        indegree.insert(n.id().to_owned(), 0);
    }
    for e in &edges {
        if !indegree.contains_key(&e.to) {
            order.push(e.to.clone());
        }
        *indegree.entry(e.to.clone()).or_insert(0) += 1;
    }
    let mut ready: Vec<String> = order
        .iter()
        .filter(|n| indegree.get(*n) == Some(&0))
        .cloned()
        .collect();
    let mut done = 0;
    while let Some(n) = ready.pop() {
        done += 1;
        for e in edges.iter().filter(|x| x.from == n) {
            let d = indegree.get(&e.to).copied().unwrap_or(0) - 1;
            indegree.insert(e.to.clone(), d);
            if d == 0 {
                ready.push(e.to.clone());
            }
        }
    }
    if done >= g.nodes.len() {
        return None;
    }
    let mut left: Vec<String> = order
        .into_iter()
        .filter(|n| indegree.get(n).is_some_and(|d| *d > 0))
        .collect();
    js_sort(&mut left);
    Some(left.into_iter().next().unwrap_or_default())
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
