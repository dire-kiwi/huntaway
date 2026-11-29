//! The documents a task's labels ask for: artifact.ts, diagram.ts, planFeedback.ts, documentGuide.ts, labels.ts,
//! planCommand.ts, documentsOnly.ts.

use serde::Deserialize;

use super::common::{BOARD_TOOLS, ask_and_finish};
use super::servers::DOCS_SERVER;

/// A document label (the contracts' `DocumentLabel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentLabel {
    Plan,
    Artifact,
    Diagram,
}

impl DocumentLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            DocumentLabel::Plan => "plan",
            DocumentLabel::Artifact => "artifact",
            DocumentLabel::Diagram => "diagram",
        }
    }

    fn named(self) -> &'static str {
        match self {
            DocumentLabel::Plan => "a plan",
            DocumentLabel::Artifact => "an artifact (a designed page)",
            DocumentLabel::Diagram => "a diagram",
        }
    }
}

/// A document a task's agent makes: its label, and the file the board kept it in before HE-122.
pub type DocumentFile = (DocumentLabel, String);

/// How to make an artifact.
pub const ARTIFACT: &str = "The artifact is a designed page, the kind you'd make as an artifact on claude.ai: a document, a visual explainer, a dashboard or a prototype. Publish it as a page with format \"html\": a complete, self-contained HTML document with its CSS in a <style> element. Before you write it, load the `artifact-design` skill if you have it and follow its design guidance (and the `dataviz` skill for charts), but don't publish with the Artifact tool or upload it anywhere else. Without that skill, design with the same care: a clear visual hierarchy, a restrained palette, generous spacing, legible type, and a layout that works from narrow to wide. Scripts don't run on a docs page, so make it work without them: draw charts as inline SVG, and show the states of an interactive prototype as pages of their own. Put its images in it too (inline SVG, or the docs server's uploads); remote images aren't shown. When the user gives feedback on it, publish a new version and say briefly what changed.";

/// How to make a diagram.
pub const DIAGRAM: &str = "The diagram is a docs page of its own: publish it with format \"html\", a complete, self-contained HTML document that draws the diagram as inline SVG, with its CSS in a <style> element (docs runs no scripts and renders no Mermaid). Pick the kind of diagram that fits what it shows (a flowchart, a sequence of calls, the states of something, the parts of a system and how they connect, …), and ground it in the real thing: read the code and use the actual names of components, calls and data. Keep it legible: a title, short labels, groups for related parts, and no more than about 30 nodes; if there's more to show, say which further diagrams would help rather than cramming them in. When the user gives feedback on it, publish a new version and say briefly what changed.";

/// How to go about a plan.
pub const PLAN_FEEDBACK: &str = "Investigate before you write, so it's grounded in specifics: read the code and name the files, modules, interfaces and data involved. Structure it so it's easy to review: the goal and what's out of scope, how things work today, the approach (with the alternatives you weighed and why not), the steps in order, each small enough to be one task for an agent, then risks and open questions. Keep it easy to scan: clear headings, tables and lists where they help, and callouts for the summary and the caveats.\n\nUntil the user approves it, each message from them is feedback on the plan: publish a new version and say briefly what changed. Publish it as MDX and put the questions you need answered in it as form fields (`RadioGroup`, `CheckboxGroup`, `Select`, `TextInput`, `TextArea`; `list_components` has them all), with your recommendation first where you can suggest one, and end it with an `<Approval />`; mention the questions at the end of your turn. The user answers them on the page and sends the answers to this task when they're ready; then fold the answers into the plan, and take the questions they settle out.";

/// The documents, for the agent: "a plan; an artifact (a designed page) and a diagram".
pub fn documents_named(files: &[DocumentFile]) -> String {
    let each: Vec<&str> = files.iter().map(|(l, _)| l.named()).collect();
    match each.len() {
        0 => String::new(),
        1 => each[0].to_string(),
        n => format!("{} and {}", each[..n - 1].join("; "), each[n - 1]),
    }
}

/// How the documents are published, and what to do with the files older tasks have.
pub fn publish_guide(files: &[DocumentFile]) -> String {
    let one = files.len() == 1;
    let mut s = format!(
        concat!(
            "\n\nPublish {} as a document with the `{}` MCP server's `publish_document` tool (its own instructions say how), ",
            "titled after the task, and give the user the URL it returns. When the user gives feedback, publish a new version of the same document ",
            "(read its latest pages first, as they may have edited it) and say briefly what changed; `get_feedback` reads their comments and answers. ",
            "Don't write it to a file for the board: the board no longer shows a task's document files."
        ),
        if one { "it" } else { "each" },
        DOCS_SERVER
    );
    for (label, file) in files {
        s += &format!(
            " If {file} exists, it's this task's {} from before documents moved to docs: start from it, but leave the file as it is.",
            label.as_str()
        );
    }
    s
}

/// How to make the document for a label. `only`: in a task that makes only documents.
pub fn document_guide(label: DocumentLabel, only: bool) -> String {
    match label {
        DocumentLabel::Plan => {
            let then = if only {
                "When the user approves the plan and asks you to, break it into tasks with `create_task`: they're recorded as this task's, and the board shows how many are done."
            } else {
                "When the user approves the plan, do what they ask with it: carry it out in this task, or break it into tasks with `create_task` (they're recorded as this task's, and the board shows how many are done)."
            };
            format!(
                "\n\nThe plan is a document that the user reads and iterates on with you. {PLAN_FEEDBACK} {then}"
            )
        }
        DocumentLabel::Artifact => format!("\n\n{ARTIFACT}"),
        DocumentLabel::Diagram => format!("\n\n{DIAGRAM}"),
    }
}

/// What a task's agent is told about the documents its labels ask for, besides its other work (labels.ts).
pub fn labels(files: &[DocumentFile]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = files.iter().map(|(l, _)| l.as_str()).collect();
    let mut s = format!(
        "\n\nThis task has the label{} {} on the board, so besides its other work you make {}.",
        if names.len() == 1 { "" } else { "s" },
        names.join(", "),
        documents_named(files)
    );
    if names.contains(&"plan") {
        s += concat!(
            " The plan comes first: publish it before you change anything else, and iterate on it with the user. Don't start on the work until the user ",
            "approves the plan and asks you to; then work from it, and keep it up to date as you go (tick off its steps, and note where you strayed from it and why)."
        );
    }
    s += &publish_guide(files);
    for (label, _) in files {
        s += &document_guide(*label, false);
    }
    s
}

/// What a `/plan` message says in place of the command: how to make the plan unless the system prompt says so already
/// (`told`), and what to plan (`rest`) (planCommand.ts).
pub fn plan_command(file: &str, rest: &str, told: bool) -> String {
    let mut s = if told {
        "Make a plan and publish it with the docs server, as your instructions for this task's plan say, and iterate on it with me before you start on the work.".to_string()
    } else {
        crate::js::trim_start(&labels(&[(DocumentLabel::Plan, file.to_string())])).to_string()
    };
    if rest.is_empty() {
        s += "\n\nMake the plan now, for the work this task is about.";
    } else {
        s += &format!("\n\nWhat to plan: {rest}");
    }
    s
}

/// A project as a documents-only task names it.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentsProject {
    pub name: String,
    pub repo_path: String,
}

/// A project of a group, as a documents-only task names it.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentsGroupProject {
    pub name: String,
    pub key: String,
    pub repo_path: String,
}

/// The group a documents-only task in no project is for.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentsGroup {
    pub name: String,
    pub projects: Vec<DocumentsGroupProject>,
}

/// What a task that makes only documents is told of itself.
#[derive(Clone, Debug, Deserialize)]
pub struct DocumentsOnlyFacts {
    /// Its key, e.g. `WEB-12`.
    pub key: String,
    pub title: String,
    pub id: String,
    pub files: Vec<DocumentFile>,
    pub project: Option<DocumentsProject>,
    pub group: Option<DocumentsGroup>,
}

fn writes(t: &DocumentsOnlyFacts) -> String {
    let mut s = match (&t.project, &t.group) {
        (Some(p), _) => format!(
            " Project: {} (repository {}, which you can read).",
            p.name, p.repo_path
        ),
        (None, Some(g)) if g.projects.is_empty() => format!(
            " The task isn't in a project but is for the group \"{}\", which has no projects at the moment.",
            g.name
        ),
        (None, Some(g)) => {
            let list: Vec<String> = g
                .projects
                .iter()
                .map(|p| format!("{} (key {}, repository {})", p.name, p.key, p.repo_path))
                .collect();
            format!(
                " The task isn't in a project but is for the group \"{}\", whose projects are: {}. You can read their repositories.",
                g.name,
                list.join("; ")
            )
        }
        (None, None) => String::new(),
    };
    let what = if t.files.is_empty() {
        "none at the moment, as it has no labels: ask the user what to make".to_string()
    } else {
        documents_named(&t.files)
    };
    s += &format!(
        concat!(
            "\n\nRather than changing code, this task makes documents: you make {}. ",
            "Your working directory is the task's own folder, where you can write freely. ",
            "Don't change the repositories, commit, push or open pull requests."
        ),
        what
    );
    if !t.files.is_empty() {
        s += &publish_guide(&t.files);
    }
    for (label, _) in &t.files {
        s += &document_guide(*label, true);
    }
    s
}

/// What a task that makes only documents is told (documentsOnly.ts).
pub fn documents_only(t: &DocumentsOnlyFacts) -> String {
    format!(
        concat!(
            "You are an agent working on task {} (\"{}\", id {}) on the Huntaway board, a kanban board where each ",
            "task is worked by its own Claude agent.{}\n\n{}\n\n{}"
        ),
        t.key,
        t.title,
        t.id,
        writes(t),
        BOARD_TOOLS,
        ask_and_finish("what you made or changed")
    )
}
