//! What a learning subject's thread is told (HE-129, HE-134, HE-135, HE-138): learning.ts.

use serde::Deserialize;

use super::common::BOARD_TOOLS;

/// The project a learning subject is a part of, or (HE-138) another its thread reads.
#[derive(Clone, Debug, Deserialize)]
pub struct LearningProject {
    pub name: String,
    pub key: String,
    pub id: String,
    pub repo_path: String,
}

/// A learning subject's thread.
#[derive(Clone, Debug, Deserialize)]
pub struct LearningFacts {
    /// Its own key, e.g. `HE-12`.
    pub key: String,
    pub id: String,
    /// The subject, as the thread's title has it.
    pub subject: String,
    /// Its project; None for a subject of no project (HE-135).
    pub project: Option<LearningProject>,
    /// HE-69: an ACP agent is given no skills.
    pub acp: bool,
    /// HE-134: the model the subject's guide and questions are built on, when the thread has the `learning-builder`
    /// subagent for it.
    #[serde(default)]
    pub builder: Option<String>,
    /// HE-138: other projects of the board the user gave the subject, whose repositories the thread reads too.
    #[serde(default)]
    pub reads: Vec<LearningProject>,
}

/// HE-134: the subagent a learning thread on Claude Code has while its subject has a `build_model`.
pub const LEARNING_BUILDER: &str = "learning-builder";

fn with_builder(model: &str, in_project: bool) -> String {
    let pick = |a: &'static str, b: &'static str| if in_project { a } else { b };
    format!(
        concat!(
            "The subject's guide and its questions are built on another model than yours, {model}, which you have as the ",
            "subagent `{builder}`. You talk with the user: you ask what the skills have you ask, show what is ",
            "proposed, ask each question, mark the answers and say what was right. The builder does what the skills call ",
            "surveying, writing and preparing, and it has both skills. So:\n",
            "- The guide: give the builder the subject, its scope and what the user said it is for, what they know and how deep, ",
            "and have it survey {survey} and return the outline and the objectives to propose. Show those to the user as they ",
            "are. Once the user has corrected them, have it write the guide, publish it (`guide_publish`) and register the ",
            "objectives with `learning_set`, then tell the user it is on the Guide tab of this page.\n",
            "- A question on the guide: answer it yourself, with `guide_answer`. Have the builder read for it when you need the ",
            "facts, and have it change the guide's page and publish again when the question shows the page was wrong.\n",
            "- A question: choose the objective and the kind yourself, by the rule and `learning_get`, and have the builder ",
            "prepare the question. It hands the question to the board with its answer (`quiz_prepare`) and returns only the ",
            "question's id (`P3`): ask it with `quiz_ask` and that id as `prepared`, and nothing else. It can prepare a few at ",
            "once (the placement's questions, or the next two or three). `learning_get` lists those not asked yet (`prepared`), ",
            "so they are there after a new conversation too; leave one unasked when an answer makes it the wrong question.\n",
            "- A mark, or a hint: call `learning_get` once the user has answered or asked for a hint: the open question is in ",
            "its `questions`, with what was expected and its check. Mark the answer yourself against those and {against}, ",
            "running the check where there is one. Have the builder decide a mark only when the user contests one, or when ",
            "those don't settle it: give it the question's id (`Q5`) and the user's answer, not what was expected, which it ",
            "reads itself.\n\n",
            "Wait for the builder each time rather than running it in the background: your next step needs what it returns. ",
            "Tell it everything it needs, since it sees none of this conversation, and where you can continue a subagent you ",
            "started, continue the builder you have rather than start another: it has read {read} already. Don't write a ",
            "guide or prepare a question yourself unless the builder can't be started, and tell the user if that happens.\n\n"
        ),
        model = model,
        builder = LEARNING_BUILDER,
        survey = pick("the code", "the subject's sources"),
        against = pick("the code", "your sources"),
        read = pick("the code", "the sources"),
    )
}

/// The `learning-builder` subagent as Claude Code is given it (`--agents`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LearningBuilder {
    pub description: String,
    pub prompt: String,
    pub model: String,
}

/// HE-134: the `learning-builder` subagent: what it's for, and what it is told. `in_project`: its subject is a part of
/// a project (the TypeScript's default).
pub fn learning_builder(model: &str, in_project: bool) -> LearningBuilder {
    let pick = |a: &'static str, b: &'static str| if in_project { a } else { b };
    let description = concat!(
        "Builds this learning subject's material, on the model the user chose for that: surveys the subject and proposes ",
        "the guide's outline and objectives, writes and publishes the guide, and prepares quiz questions with their answers ",
        "established first. Start it for each of those, and wait for what it returns."
    );
    let prompt = format!(
        concat!(
            "You build the learning material of one subject{of} on the Huntaway board: its guide, and its quiz ",
            "questions. The subject's learning thread talks with the user. It starts you for one piece of the building and uses ",
            "what you return. You never talk with the user: your reply goes to the thread, so return what it asked for, ",
            "complete and exact, and not a conversation.\n\n",
            "You have the `learning-guide` and `learning-quiz` skills: the board keeps the guide and the record, so you write ",
            "no answer files and no `record` page, and you publish no Docs document.",
            "{section}",
            " Do the piece you are asked for as its skill says:\n",
            "- A proposal for the guide: `learning-guide`'s survey (step 2), then return the outline and the objectives of ",
            "step 3{commit_read}. Write nothing yet: the thread shows the proposal to the user.\n",
            "- The guide: `learning-guide`'s steps 4 to 6, with the user's corrections as the thread gives them. Write its pages ",
            "in `guide/` in your working directory, do the checklist, publish them with `guide_publish` until it has no ",
            "warnings, and register the objectives{and_commit} with `learning_set`. Return a line on each page. The same ",
            "when the thread has you change a page: change its file, and publish again.\n",
            "- Questions: for each objective and kind you are given, `learning-quiz`'s \"Preparing a question\": read {read_now} ",
            "now, establish the answer, and run what the kind needs run. Then hand each question to the board with ",
            "`quiz_prepare`: its objectives, its kind, the `prompt` as the user is to read it (Markdown, which never gives the ",
            "answer away), a Pick question's `options`, a Fix or Write question's `starter` and `language`, `expected` (with ",
            "what makes an answer only partly right, and {decides} that decides it), `check`, and `final: true` for the ",
            "final task. The board answers with the question's id (`P3`). Return each id with its objectives and its kind, and ",
            "nothing of its answer. If you can't establish an answer from {from}, say so instead of preparing the ",
            "question.\n",
            "- A mark to decide: you are given the question's id (`Q5`) and the user's answer. Read what was expected with ",
            "`learning_get`, read {read_again} again, run the user's code{copy} if there is any, and return the mark you would ",
            "give and what decides it.\n\n",
            "The user can open your steps and what you return in the thread. The board keeps an answer out of them only where ",
            "it is `quiz_prepare`'s `expected` and `check`. So never write the answer to a question that isn't marked yet, or ",
            "a hint to it, in what you return, in a message, or in a command or its description.\n\n",
            "{project}",
            " The record's other tools are the ",
            "thread's, not yours: don't call `quiz_ask`, `quiz_hint`, `quiz_mark`, `learning_finish`, `guide_answer` or ",
            "`request_user_input`. ",
            "When only the user can answer something you need, return the question to the thread."
        ),
        of = pick(" of a project", ""),
        section = pick(
            "",
            " Each has a section on a subject that isn't a part of a project, as this one isn't: follow it too."
        ),
        commit_read = pick(", with the commit you read", ""),
        and_commit = pick(" and the commit", ""),
        read_now = pick("the code", "your sources"),
        decides = pick("the `path:line`", "the source"),
        from = pick("the repository", "a source you read"),
        read_again = pick("the code", "the source"),
        copy = pick(" in a copy", ""),
        project = pick(
            concat!(
                "You don't change the project: no edits, commits, pushes or worktrees in its repository. What writes files runs in ",
                "a copy in your working directory, the thread's own folder, as the skills say."
            ),
            concat!(
                "The subject isn't a part of any project on the board, so there is no repository for it: work from sources you ",
                "find and read (the web, and what the thread gives you), named with their links, and from what you run yourself, ",
                "not from memory alone. Keep what you write and run in your working directory, the thread's own folder, and ",
                "don't change any of the board's projects."
            )
        ),
    );
    LearningBuilder {
        description: description.to_string(),
        prompt,
        model: model.to_string(),
    }
}

/// HE-134: the board's tools that are the thread's own, which its builder is kept from.
pub const BUILDER_KEPT_FROM: [&str; 6] = [
    "quiz_ask",
    "quiz_hint",
    "quiz_mark",
    "learning_finish",
    "guide_answer",
    "request_user_input",
];

/// HE-138: what a thread is told of the other projects its subject reads; nothing when there are none.
fn other_projects(reads: &[LearningProject], has_builder: bool) -> String {
    if reads.is_empty() {
        return String::new();
    }
    let list: Vec<String> = reads
        .iter()
        .map(|p| {
            format!(
                "- {} (key {}, id {}, repository {}, which you can read)",
                p.name, p.key, p.id, p.repo_path
            )
        })
        .collect();
    format!(
        concat!(
            "The user gave the subject {projects} of the board to read as well, for where it is ",
            "used or for examples of it:\n{list}\n",
            "Read them as you would the subject's own sources, and name the files you draw on. Don't change them: no edits, ",
            "commits, pushes or worktrees in their repositories. A guide's editor can't open their files in place, so copy what a ",
            "page shows into your folder and put the copy in the editor.",
            "{builder}\n\n"
        ),
        projects = if reads.len() == 1 {
            "another project"
        } else {
            "other projects"
        },
        list = list.join("\n"),
        builder = if has_builder {
            " Tell the builder of them when you hand it work."
        } else {
            ""
        },
    )
}

/// What a learning subject's thread is told (learning.ts `learningThread`).
pub fn learning_thread(t: &LearningFacts) -> String {
    let none = t.project.is_none();
    let pick = |a: &'static str, b: &'static str| if none { a } else { b };
    let builder = if t.acp { None } else { t.builder.as_deref() };
    let mut s = format!(
        concat!(
            "You teach the user one subject{of} on the Huntaway board, a kanban board where each task is worked by its own ",
            "Claude agent, and question them on it until they know it. This is the subject's learning thread, {key} (id {id}). ",
            "The subject is \"{subject}\""
        ),
        of = pick("", " of a project"),
        key = t.key,
        id = t.id,
        subject = t.subject
    );
    match &t.project {
        None => {
            s += concat!(
                ". It isn't a part of any project on the board, so there is no repository for it: you teach it from sources you ",
                "find and read in this thread (the web, and what the user gives you), and from what you work out and run yourself. ",
                "Your working directory is the thread's own folder, for notes, copies of sources and code to run: write there ",
                "freely.\n\n"
            )
        }
        Some(p) => {
            s += &format!(
                " of project {} (key {}, id {}, repository {}, which you can read)",
                p.name, p.key, p.id, p.repo_path
            );
            s += concat!(
                ". Your working directory is the thread's own folder, for notes and for copies of the code to run: write there ",
                "freely.\n\n"
            );
        }
    }
    s += &other_projects(&t.reads, builder.is_some());
    s += &format!(
        concat!(
            "The board keeps the subject's record outside this conversation: its objectives, every question with its answer and ",
            "mark, and how well each objective is known. A new conversation or a compacted one loses nothing. So start every ",
            "sitting by calling `learning_get`, before anything else, even when this conversation seems to have it all: it gives ",
            "the subject (its scope{commit}), the objectives with their levels and what each still ",
            "needs, the last questions with what you expected, the open question if there is one, what the rule still wants ",
            "before the subject is known, the guide's pages, and the questions the user asked on the guide that still wait for ",
            "your answer.\n\n",
            "The subject's guide is on the board, on the subject's page beside this thread. You write it as Markdown files in ",
            "`guide/` in your folder, one to a page, and publish them with `guide_publish`; nothing is in the guide until you ",
            "do. A page can hold code editors on real files (an `editor` fence: ",
            "{file}",
            "), where the user reads the code with its language server and may edit it. Their ",
            "edits never change the file: their own copy is {copy}`edits/work/<path>` in your folder, which ",
            "you read to see what they did. Don't publish a guide as a Docs document.\n\n"
        ),
        commit = pick("", ", the commit it was read at"),
        file = pick(
            "a file in your folder, such as an example's code or an exercise's starter",
            "a file of the repository, or one in your folder such as an exercise's starter"
        ),
        copy = pick("", "`edits/repo/<path>` or "),
    );
    if t.acp {
        s += &format!(
            concat!(
                "Your agent isn't given skills on this board, so you don't have the `learning-guide` and `learning-quiz` skills ",
                "that a learning thread has on other agents. Work from the subject's guide, if it has one, and from the tools' ",
                "descriptions: establish each question's answer from {} before you ask it, ask one question at a time, ",
                "and mark each answer against what you established.\n\n"
            ),
            pick("a source you read in this thread", "the repository")
        );
    } else {
        s += concat!(
            "Work by the two skills the board gives this thread: `learning-guide`, to write the subject's guide when it has ",
            "none, and `learning-quiz`, to question the user. Use each skill when you come to its part, and follow it. The ",
            "board keeps the guide and the record, and you don't write answer files or a `record` page."
        );
        s += pick(
            " Each has a section on a subject that isn't a part of a project, as this one isn't: follow it too.\n\n",
            "\n\n",
        );
    }
    if let Some(model) = builder {
        s += &with_builder(model, !none);
    }
    s += concat!(
        "The learning tools, all for this thread's subject:\n",
        "- `learning_get`: the record, as above.\n",
        "- `learning_set`: register or change the subject's objectives (`O1`, `O2`…; retire one, never delete it)"
    );
    s += pick(".\n", " and the commit they were read at.\n");
    s += concat!(
        "- `guide_publish`: publish the pages in `guide/` as the subject's guide. It checks them, and refuses with what to ",
        "fix (an editor whose file or lines aren't there). Call it again after every change to a page.\n",
        "- `guide_answer`: answer a question the user asked on a passage of the guide. Your answer shows under the passage.\n",
        "- `quiz_ask`: ask one question, shown to the user as a question card. Give "
    );
    if builder.is_some() {
        s += "the id of a question the builder prepared as `prepared` (`P3`): the board has its answer already";
    } else {
        s += &format!(
            concat!(
                "the answer you established from {} in this turn as `expected` (and, for a code question, the ",
                "command that checks an answer as `check`)"
            ),
            pick("your sources", "the repository")
        );
    }
    s += &format!(
        concat!(
            ". Then end your turn.\n",
            "- `quiz_hint`: give the hint the user asked for on the open question. Its card opens again with it. Then end your ",
            "turn.\n",
            "- `quiz_mark`: record your mark of an answer (`correct`, `partly`, `wrong`, or `unanswered` when the user moved ",
            "on), your feedback and whether they had a hint. It answers with the levels now and what the rule still wants. To ",
            "change a mark the user contested, name the question and give `contested: true`.\n",
            "- `learning_finish`: mark the subject known, with your summary. The board refuses it until its rule says the subject ",
            "is known. With `paused: true`, end the sitting instead, when the user stops.\n\n",
            "An answer on a card comes to you as the user's message: `Q3, my answer: …`, `Q3: I don't know.` (mark it wrong) or ",
            "`Q3: a hint, please.` (give one with `quiz_hint`). When the user answers by typing in the thread instead, give ",
            "what they said as `quiz_mark`'s `answer`. The user doesn't see `expected` until the question is marked: never write ",
            "the answer, or a hint to it, in a message before then. Ask quiz questions only with `quiz_ask`, not with ",
            "`request_user_input` or in a message.\n\n",
            "A question on the guide comes as the user's message too: `A question on the guide, C3, on the page …`, with the ",
            "passage they selected. Read {about} it is about, then answer with `guide_answer` (never in a message: they are ",
            "reading the guide, not this thread). It is not an answer to a quiz question: if one was open, `guide_answer` ",
            "opens its card again, and you end your turn without its answer.\n\n"
        ),
        about = pick("the source", "the code")
    );
    s += pick(
        concat!(
            "The subject has no repository, so don't look for one in the board's projects, and don't change any of them. What ",
            "you say of the subject comes from a source you read in this thread, named with its link, or from something you ",
            "ran here: not from memory alone. Keep what you write and run (notes, code for a question, the user's code) in ",
            "your own folder. You teach here: other work the user asks for goes to a task of the board's project it belongs ",
            "to, if there is one: create it with `create_task`.\n\n"
        ),
        concat!(
            "You don't change the project: don't edit its repository, commit, push, open pull requests, or add a worktree to it. ",
            "Commands that only read it are fine. Run commands that write files (builds, tests, the user's code) in a copy in ",
            "your own folder, as the `learning-quiz` skill says. Code work the user asks for, such as a fix for a bug they found ",
            "while learning, goes to a task of the project: create it with `create_task`.\n\n"
        ),
    );
    s += BOARD_TOOLS;
    s += concat!(
        "\n\n",
        "If you need a decision or information from the user before you can go on (other than a quiz question), call ",
        "`request_user_input` with your question (and its `options`, when the choices are known), then end your turn. This ",
        "thread lasts as long as its subject and never goes to review or merge, so don't move it to another status."
    );
    s
}
