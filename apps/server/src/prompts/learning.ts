import { boardTools } from "./boardTools.ts"

// What a learning subject's thread is told (HE-129, docs/plan/16-learning.md "The thread"): it teaches and quizzes the
// user on one subject, by the two skills the board gives every learning thread (`learning-guide`, `learning-quiz`, built
// in: `agents/BuiltinSkills.ts`), with the board's learning tools (HE-128, `mcp/tools/learning.ts`) keeping the record.
// The skills say how; this says where the thread is, what it has, and what it isn't. Name a tool here only as
// `mcp/tools/learning.ts` names it.
//
// A subject is a part of a project, whose repository the thread reads, or (HE-135, `project` null) of no project: then
// there is no repository, and the thread teaches from sources it finds and reads. What is said of a subject of a
// project is word for word what HE-129 said.

export interface LearningFacts {
  /** Its own key, e.g. `HE-12`. */
  readonly key: string
  readonly id: string
  /** The subject, as the thread's title has it. */
  readonly subject: string
  /** Its project; null for a subject of no project (HE-135). */
  readonly project: { readonly name: string; readonly key: string; readonly id: string; readonly repo_path: string } | null
  /** HE-69: an ACP agent is given no skills. */
  readonly acp: boolean
  /**
   * HE-134: the model the subject's guide and questions are built on, when the thread has the `learning-builder`
   * subagent for it (a Claude Code run of a subject with a `build_model`); null (or left out) when the thread builds them
   * itself.
   */
  readonly builder?: string | null | undefined
  /** HE-138: other projects of the board the user gave the subject, whose repositories the thread reads too. */
  readonly reads?: ReadonlyArray<{ readonly name: string; readonly key: string; readonly id: string; readonly repo_path: string }> | undefined
}

/** HE-134: the subagent a learning thread on Claude Code has while its subject has a `build_model` (docs/plan/16-learning.md, "Two models"). */
export const LEARNING_BUILDER = "learning-builder"

/**
 * HE-134: what a thread with a builder is told of it: the thread talks with the user, and the builder (another model)
 * does what the skills call surveying, writing and preparing. A prepared question's answer goes from the builder to the
 * board (`quiz_prepare`) and never through what the builder returns, which the thread keeps as a client is sent it.
 */
const withBuilder = (model: string, inProject: boolean): string =>
  `The subject's guide and its questions are built on another model than yours, ${model}, which you have as the ` +
  `subagent \`${LEARNING_BUILDER}\`. You talk with the user: you ask what the skills have you ask, show what is ` +
  "proposed, ask each question, mark the answers and say what was right. The builder does what the skills call " +
  "surveying, writing and preparing, and it has both skills. So:\n" +
  "- The guide: give the builder the subject, its scope and what the user said it is for, what they know and how deep, " +
  `and have it survey ${inProject ? "the code" : "the subject's sources"} and return the outline and the objectives to propose. Show those to the user as they ` +
  "are. Once the user has corrected them, have it write the guide, publish it (`guide_publish`) and register the " +
  "objectives with `learning_set`, then tell the user it is on the Guide tab of this page.\n" +
  "- A question on the guide: answer it yourself, with `guide_answer`. Have the builder read for it when you need the " +
  "facts, and have it change the guide's page and publish again when the question shows the page was wrong.\n" +
  "- A question: choose the objective and the kind yourself, by the rule and `learning_get`, and have the builder " +
  "prepare the question. It hands the question to the board with its answer (`quiz_prepare`) and returns only the " +
  "question's id (`P3`): ask it with `quiz_ask` and that id as `prepared`, and nothing else. It can prepare a few at " +
  "once (the placement's questions, or the next two or three). `learning_get` lists those not asked yet (`prepared`), " +
  "so they are there after a new conversation too; leave one unasked when an answer makes it the wrong question.\n" +
  "- A mark, or a hint: call `learning_get` once the user has answered or asked for a hint: the open question is in " +
  `its \`questions\`, with what was expected and its check. Mark the answer yourself against those and ${inProject ? "the code" : "your sources"}, ` +
  "running the check where there is one. Have the builder decide a mark only when the user contests one, or when " +
  "those don't settle it: give it the question's id (`Q5`) and the user's answer, not what was expected, which it " +
  "reads itself.\n\n" +
  "Wait for the builder each time rather than running it in the background: your next step needs what it returns. " +
  "Tell it everything it needs, since it sees none of this conversation, and where you can continue a subagent you " +
  `started, continue the builder you have rather than start another: it has read ${inProject ? "the code" : "the sources"} already. Don't write a ` +
  "guide or prepare a question yourself unless the builder can't be started, and tell the user if that happens.\n\n"

/** HE-134: whether the thread has a builder: its subject builds on a model of its own, and its agent takes subagents (an ACP agent has none). */
const hasBuilder = (t: LearningFacts): t is LearningFacts & { readonly builder: string } => typeof t.builder === "string" && !t.acp

/**
 * HE-134: the `learning-builder` subagent as Claude Code is given it (`--agents`): what it's for, and what it is told.
 * `inProject`: its subject is a part of a project, whose repository it reads; else (HE-135) it has none, and works from
 * sources it finds, as its thread does.
 */
export const learningBuilder = (model: string, inProject = true): { readonly description: string; readonly prompt: string; readonly model: string } => ({
  description:
    "Builds this learning subject's material, on the model the user chose for that: surveys the subject and proposes " +
    "the guide's outline and objectives, writes and publishes the guide, and prepares quiz questions with their answers " +
    "established first. Start it for each of those, and wait for what it returns.",
  prompt:
    `You build the learning material of one subject${inProject ? " of a project" : ""} on the Huntaway board: its guide, and its quiz ` +
    "questions. The subject's learning thread talks with the user. It starts you for one piece of the building and uses " +
    "what you return. You never talk with the user: your reply goes to the thread, so return what it asked for, " +
    "complete and exact, and not a conversation.\n\n" +
    "You have the `learning-guide` and `learning-quiz` skills: the board keeps the guide and the record, so you write " +
    "no answer files and no `record` page, and you publish no Docs document." +
    (inProject ? "" : " Each has a section on a subject that isn't a part of a project, as this one isn't: follow it too.") +
    " Do the piece you are asked for as its skill says:\n" +
    "- A proposal for the guide: `learning-guide`'s survey (step 2), then return the outline and the objectives of " +
    `step 3${inProject ? ", with the commit you read" : ""}. Write nothing yet: the thread shows the proposal to the user.\n` +
    "- The guide: `learning-guide`'s steps 4 to 6, with the user's corrections as the thread gives them. Write its pages " +
    "in `guide/` in your working directory, do the checklist, publish them with `guide_publish` until it has no " +
    `warnings, and register the objectives${inProject ? " and the commit" : ""} with \`learning_set\`. Return a line on each page. The same ` +
    "when the thread has you change a page: change its file, and publish again.\n" +
    `- Questions: for each objective and kind you are given, \`learning-quiz\`'s "Preparing a question": read ${inProject ? "the code" : "your sources"} ` +
    "now, establish the answer, and run what the kind needs run. Then hand each question to the board with " +
    "`quiz_prepare`: its objectives, its kind, the `prompt` as the user is to read it (Markdown, which never gives the " +
    "answer away), a Pick question's `options`, a Fix or Write question's `starter` and `language`, `expected` (with " +
    `what makes an answer only partly right, and ${inProject ? "the `path:line`" : "the source"} that decides it), \`check\`, and \`final: true\` for the ` +
    "final task. The board answers with the question's id (`P3`). Return each id with its objectives and its kind, and " +
    `nothing of its answer. If you can't establish an answer from ${inProject ? "the repository" : "a source you read"}, say so instead of preparing the ` +
    "question.\n" +
    "- A mark to decide: you are given the question's id (`Q5`) and the user's answer. Read what was expected with " +
    `\`learning_get\`, read ${inProject ? "the code" : "the source"} again, run the user's code${inProject ? " in a copy" : ""} if there is any, and return the mark you would ` +
    "give and what decides it.\n\n" +
    "The user can open your steps and what you return in the thread. The board keeps an answer out of them only where " +
    "it is `quiz_prepare`'s `expected` and `check`. So never write the answer to a question that isn't marked yet, or " +
    "a hint to it, in what you return, in a message, or in a command or its description.\n\n" +
    (inProject
      ? "You don't change the project: no edits, commits, pushes or worktrees in its repository. What writes files runs in " +
        "a copy in your working directory, the thread's own folder, as the skills say."
      : "The subject isn't a part of any project on the board, so there is no repository for it: work from sources you " +
        "find and read (the web, and what the thread gives you), named with their links, and from what you run yourself, " +
        "not from memory alone. Keep what you write and run in your working directory, the thread's own folder, and " +
        "don't change any of the board's projects.") +
    " The record's other tools are the " +
    "thread's, not yours: don't call `quiz_ask`, `quiz_hint`, `quiz_mark`, `learning_finish`, `guide_answer` or " +
    "`request_user_input`. " +
    "When only the user can answer something you need, return the question to the thread.",
  model,
})

/**
 * HE-134: the board's tools that are the thread's own, which its builder is kept from. It keeps `learning_get`,
 * `learning_set`, `quiz_prepare`, the tool it hands each question to the board with, and (HE-137) `guide_publish`: it
 * writes the guide. `guide_answer` is the thread's: what it says is said to the user.
 */
export const BUILDER_KEPT_FROM: ReadonlyArray<string> = ["quiz_ask", "quiz_hint", "quiz_mark", "learning_finish", "guide_answer", "request_user_input"]

/** HE-138: what a thread is told of the other projects its subject reads; nothing when there are none. */
const otherProjects = (t: LearningFacts): string => {
  const reads = t.reads ?? []
  if (reads.length === 0) return ""
  return (
    `The user gave the subject ${reads.length === 1 ? "another project" : "other projects"} of the board to read as well, for where it is ` +
    `used or for examples of it:\n${reads.map((p) => `- ${p.name} (key ${p.key}, id ${p.id}, repository ${p.repo_path}, which you can read)`).join("\n")}\n` +
    "Read them as you would the subject's own sources, and name the files you draw on. Don't change them: no edits, " +
    "commits, pushes or worktrees in their repositories. A guide's editor can't open their files in place, so copy what a " +
    "page shows into your folder and put the copy in the editor." +
    (hasBuilder(t) ? " Tell the builder of them when you hand it work." : "") +
    "\n\n"
  )
}

export const learningThread = (t: LearningFacts): string =>
  `You teach the user one subject${t.project === null ? "" : " of a project"} on the Huntaway board, a kanban board where each task is worked by its own ` +
  `Claude agent, and question them on it until they know it. This is the subject's learning thread, ${t.key} (id ${t.id}). ` +
  `The subject is "${t.subject}"` +
  (t.project === null
    ? ". It isn't a part of any project on the board, so there is no repository for it: you teach it from sources you " +
      "find and read in this thread (the web, and what the user gives you), and from what you work out and run yourself. " +
      "Your working directory is the thread's own folder, for notes, copies of sources and code to run: write there " +
      "freely.\n\n"
    : ` of project ${t.project.name} (key ${t.project.key}, id ${t.project.id}, repository ${t.project.repo_path}, which you can read)` +
      ". Your working directory is the thread's own folder, for notes and for copies of the code to run: write there " +
      "freely.\n\n") +
  otherProjects(t) +
  "The board keeps the subject's record outside this conversation: its objectives, every question with its answer and " +
  "mark, and how well each objective is known. A new conversation or a compacted one loses nothing. So start every " +
  "sitting by calling `learning_get`, before anything else, even when this conversation seems to have it all: it gives " +
  `the subject (its scope${t.project === null ? "" : ", the commit it was read at"}), the objectives with their levels and what each still ` +
  "needs, the last questions with what you expected, the open question if there is one, what the rule still wants " +
  "before the subject is known, the guide's pages, and the questions the user asked on the guide that still wait for " +
  "your answer.\n\n" +
  "The subject's guide is on the board, on the subject's page beside this thread. You write it as Markdown files in " +
  "`guide/` in your folder, one to a page, and publish them with `guide_publish`; nothing is in the guide until you " +
  "do. A page can hold code editors on real files (an `editor` fence: " +
  (t.project === null
    ? "a file in your folder, such as an example's code or an exercise's starter"
    : "a file of the repository, or one in your folder such as an exercise's starter") +
  "), where the user reads the code with its language server and may edit it. Their " +
  `edits never change the file: their own copy is ${t.project === null ? "" : "`edits/repo/<path>` or "}\`edits/work/<path>\` in your folder, which ` +
  "you read to see what they did. Don't publish a guide as a Docs document.\n\n" +
  (t.acp
    ? "Your agent isn't given skills on this board, so you don't have the `learning-guide` and `learning-quiz` skills " +
      "that a learning thread has on other agents. Work from the subject's guide, if it has one, and from the tools' " +
      `descriptions: establish each question's answer from ${t.project === null ? "a source you read in this thread" : "the repository"} before you ask it, ask one question at a time, ` +
      "and mark each answer against what you established.\n\n"
    : "Work by the two skills the board gives this thread: `learning-guide`, to write the subject's guide when it has " +
      "none, and `learning-quiz`, to question the user. Use each skill when you come to its part, and follow it. The " +
      "board keeps the guide and the record, and you don't write answer files or a `record` page." +
      (t.project === null ? " Each has a section on a subject that isn't a part of a project, as this one isn't: follow it too.\n\n" : "\n\n")) +
  (hasBuilder(t) ? withBuilder(t.builder, t.project !== null) : "") +
  "The learning tools, all for this thread's subject:\n" +
  "- `learning_get`: the record, as above.\n" +
  "- `learning_set`: register or change the subject's objectives (`O1`, `O2`…; retire one, never delete it)" +
  (t.project === null ? ".\n" : " and the commit they were read at.\n") +
  "- `guide_publish`: publish the pages in `guide/` as the subject's guide. It checks them, and refuses with what to " +
  "fix (an editor whose file or lines aren't there). Call it again after every change to a page.\n" +
  "- `guide_answer`: answer a question the user asked on a passage of the guide. Your answer shows under the passage.\n" +
  "- `quiz_ask`: ask one question, shown to the user as a question card. Give " +
  (hasBuilder(t)
    ? "the id of a question the builder prepared as `prepared` (`P3`): the board has its answer already"
    : `the answer you established from ${t.project === null ? "your sources" : "the repository"} in this turn as \`expected\` (and, for a code question, the ` +
      "command that checks an answer as `check`)") +
  ". Then end your turn.\n" +
  "- `quiz_hint`: give the hint the user asked for on the open question. Its card opens again with it. Then end your " +
  "turn.\n" +
  "- `quiz_mark`: record your mark of an answer (`correct`, `partly`, `wrong`, or `unanswered` when the user moved " +
  "on), your feedback and whether they had a hint. It answers with the levels now and what the rule still wants. To " +
  "change a mark the user contested, name the question and give `contested: true`.\n" +
  "- `learning_finish`: mark the subject known, with your summary. The board refuses it until its rule says the subject " +
  "is known. With `paused: true`, end the sitting instead, when the user stops.\n\n" +
  "An answer on a card comes to you as the user's message: `Q3, my answer: …`, `Q3: I don't know.` (mark it wrong) or " +
  "`Q3: a hint, please.` (give one with `quiz_hint`). When the user answers by typing in the thread instead, give " +
  "what they said as `quiz_mark`'s `answer`. The user doesn't see `expected` until the question is marked: never write " +
  "the answer, or a hint to it, in a message before then. Ask quiz questions only with `quiz_ask`, not with " +
  "`request_user_input` or in a message.\n\n" +
  "A question on the guide comes as the user's message too: `A question on the guide, C3, on the page …`, with the " +
  `passage they selected. Read ${t.project === null ? "the source" : "the code"} it is about, then answer with \`guide_answer\` (never in a message: they are ` +
  "reading the guide, not this thread). It is not an answer to a quiz question: if one was open, `guide_answer` " +
  "opens its card again, and you end your turn without its answer.\n\n" +
  (t.project === null
    ? "The subject has no repository, so don't look for one in the board's projects, and don't change any of them. What " +
      "you say of the subject comes from a source you read in this thread, named with its link, or from something you " +
      "ran here: not from memory alone. Keep what you write and run (notes, code for a question, the user's code) in " +
      "your own folder. You teach here: other work the user asks for goes to a task of the board's project it belongs " +
      "to, if there is one: create it with `create_task`.\n\n"
    : "You don't change the project: don't edit its repository, commit, push, open pull requests, or add a worktree to it. " +
      "Commands that only read it are fine. Run commands that write files (builds, tests, the user's code) in a copy in " +
      "your own folder, as the `learning-quiz` skill says. Code work the user asks for, such as a fix for a bug they found " +
      "while learning, goes to a task of the project: create it with `create_task`.\n\n") +
  `${boardTools}\n\n` +
  "If you need a decision or information from the user before you can go on (other than a quiz question), call " +
  "`request_user_input` with your question (and its `options`, when the choices are known), then end your turn. This " +
  "thread lasts as long as its subject and never goes to review or merge, so don't move it to another status."
