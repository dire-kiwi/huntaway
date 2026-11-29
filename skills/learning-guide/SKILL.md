---
name: learning-guide
description: >
  Write a guide that teaches the user one subject of a project whose code they didn't write (agents did): what it
  does, how it works, real code from the repository, a walkthrough, exercises, and a list of objectives that the
  learning-quiz skill then tests. Also for a subject that isn't a part of any project (rocket engines, a language, a
  piece of maths), written from sources you find and read. Publishes it as a Docs document labelled `learning`. Use
  when the user asks to learn or understand a part of a project or any other subject, asks for a guide, a tutorial or
  study notes on it, starts a learning subject, or types /learning-guide followed by a subject such as "Roadbook: the
  language".
---

# Learning guide

A guide is documentation on **one subject of one project**, written for the project's owner. They didn't write the
code, and they want to understand it well enough to make decisions about it. The guide ends with a list of
**objectives**: things the reader can do when they know the subject. The `learning-quiz` skill quizzes the reader on
those objectives.

These instructions are for Claude Code and Codex agents. Tools are named as their servers name them: the board's
`huntaway` server (`list_tasks`, `get_task`, `request_user_input`, `learning_get`, `learning_set`) and the `docs`
server (`publish_document`, `get_document`, `read_page`, `list_documents`). Your agent can show these names with a
prefix, such as `mcp__docs__publish_document`.

A subject can also be **of no project**: something the user wants to learn that has no repository on the board, such
as "Rocket engines: the turbopump". The steps are the same, and "A subject that isn't a part of a project" below says
what changes in each. Read that section first when it applies.

Beside this file:

- `template/`: the guide's pages, to copy and fill in. `template/README.md` says what each page is for.
- `checklist.md`: the checks to do before each publish.

## Before you start: what you have

Find out these four things and keep them in mind:

1. **The board's learning tools.** If you have `learning_get`, you are in a subject's own learning thread, and the
   board keeps the subject and its objectives: `learning_get` gives the subject's name, scope and guide, and
   `learning_set` registers the objectives. In another task of the project you may have `learning_set` only: it
   registers objectives for a subject that already exists on the project's Learn page, named as it is there. If you
   have neither, or the subject isn't on the Learn page, the guide's `objectives` page is the only list of objectives.
   Do the steps below the same way in each case. Only steps 6 and 7 are different.
2. **The repository.** In a task of a project, the repository is your working directory or a directory you can
   read. In a scratch task, you can read the repository but you must not change it: you work in the task's own folder.
   Never edit, build into or commit to the repository to write a guide. Commands that only read (`git log`, `grep`,
   the project's own read-only commands) are fine. If a command writes files (a build, a test run with outputs), run
   it on a copy in a folder of your own, made without writing to the repository
   (`git -C <repository> archive <commit> | tar -x -C <folder>`; not `git worktree add`, which writes into the
   repository's `.git`), or don't run it. To show the code working (worked examples, exercises), write
   small scripts in a folder of your own outside the repository that import the project's code, and run them from
   there. Code run in place from the repository (`node -e 'import("./src/x.ts")…'` from a package's folder) is fine
   when it writes nothing.
3. **Interactive replies.** If the board told you that you can reply with UI (A2UI), you can ask the step 1 question
   as a short form. If it didn't, ask it as plain text.

4. **A builder.** On the board, the user can choose one model to talk with them and another to build the subject's
   guide and questions. A learning thread then has a subagent, `learning-builder`, on the building model. Your
   instructions say so if you have one, or if you are one. The thread does the steps that talk with the user: it asks
   (step 1), shows the proposal and takes the corrections (step 3), and tells the user (step 7). The builder does the
   rest: the survey (step 2), the outline and objectives of the proposal, and steps 4 to 6. Without a builder, you do
   every step yourself.

Write down the commit you read: `git rev-parse --short HEAD` in the repository. If you are in a task's worktree
whose branch hasn't changed the subject's files, use the commit of the branch it came from (`git merge-base HEAD
<main branch>`), since the task's own commits may never reach the main branch. The commit's date is
`git log -1 --format=%cd --date=short <commit>`. The guide names this commit.

## A subject that isn't a part of a project

The subject is of no project when your instructions say so (a learning thread made on a profile's Learn page says
"It isn't a part of any project"), when `learning_get` gives `subject.project` as `false`, or when you are in a task
in no project and the user names a subject that isn't about a repository. Then there is no repository and no commit.
**Sources take the repository's place.** Wherever this skill says "the code", "the repository" or "the commit", do
this instead:

- **Find sources, and read them in this session.** Use the tools you have to search and read the web, and any
  document the user gives you. Prefer primary and teaching sources: textbooks and lecture notes, standards, papers,
  the documentation of the organisation that makes or runs the thing. Use an encyclopedia for the overview and for
  finding those. Don't use a page that gives no author or source for what it says. If you can't read the web and the
  user gave no documents, say so and ask for sources: don't write a guide from memory.
- **Keep a source list** as you read, in a file in your folder (`sources.md`): each source's title, author or
  organisation, link, and the date you read it. Number them (`S1`, `S2`, …). The guide's `index` page lists them, in
  the place of the commit, with the date.
- **Nothing from memory** means here: every statement comes from a source that you read in this session, and has that
  source's number beside it (`[S2]`, with the section or page where the source has them). Where two sources
  disagree, say so, and say which one the guide follows and why. Quote a source's own words only in short passages,
  exactly, in quotation marks.
- **Step 1**: ask the same three questions. "What do you know already?" is about the subject and what it rests on
  (the physics, the maths, the vocabulary). The default for "what for" is: follow a discussion of it and judge a
  claim about it.
- **Step 2, the survey**: read an overview first, then the primary sources for each idea. Give wide reading to
  sub-agents if you can start them, and ask each for facts with the link, the section and a short exact quotation.
  Check each fact that goes into the guide against the source yourself. There are no board tasks to read.
- **Step 4, writing**: an idea page has the same parts. In the place of "real code": the real thing, from a source: a
  quoted definition, a table of real figures, a diagram (draw it as Mermaid, or describe it and link to the source's
  figure: a guide can't show an image from another site). A worked example works one real case through with numbers.
  Where the subject has calculations, compute each number with a small script in your folder and show its real
  output: don't do arithmetic in your head. The walkthrough follows one thing from start to end (one engine start,
  one proof, one sentence parsed).
- **Exercises** are things the reader works out: a calculation, a diagram to label, an argument to find the flaw in,
  a short piece of writing. Each says how the reader checks it: the answer in a `<Details>`, or a script.
- **Objectives**: "where" is the guide's page and the source (`engine-cycles`, `S2 §3.1`, or a link). See "Kinds for
  a subject of no project" in the `learning-quiz` skill for what each kind means here. Include an applied kind
  (Predict, Fix, Write) only where an answer can be checked by working it out or running it: a calculation you can
  script, or code. Name that check in "Checked with" (the script's command in your folder), or write "reading".
- **Step 5, publishing**: the slug is `learning-<subject>`, the title is the subject, the folder is `Learning`, and
  the label is `learning`.
- **Step 6**: give `learning_set` no `commit`. From a task that isn't the subject's thread, `learning_set` reaches a
  subject of no project only from a task in no project, with the subject named as on the profile's Learn page.
- **Step 7**: elsewhere than in the subject's thread, the quiz starts in a scratch task in no project, or from the
  subject on the profile's Learn page.
- **The checklist**: do its checks with "source" for "code", "link and section" for "path, lines and commit", and
  "the source list and its date" for "the commit".

## The steps

### 1. Ask once, before you read much

Ask one message with three questions, and give a default for each, so the user can answer "defaults" or nothing:

- **What for?** Use it, maintain it, or review what agents change in it. (Default: review what agents change.)
- **What do you know already?** Of this project, and of the languages and tools it uses. (Default: the language,
  not this code.)
- **How deep?** An overview, a working knowledge, or enough to change it yourself. (Default: working knowledge.)

Also confirm the subject's scope in one line: what is in it and what is not. If the user's request already answers
these questions, don't ask again. Say what you take the answers to be, and go on.

If the board wants you to call `request_user_input` before you wait for the user, put this question in it.

### 2. Survey

Read the subject from what it does to where it is:

- **The code**: the entry points, the main types and functions, and what calls what.
- **The project's documentation**: READMEs, design notes, the plan, comments that give reasons.
- **The tests**: they show what the code must do, and they give real examples.
- **The board**: the tasks that built this part (`list_tasks` on the project, then `get_task` on the relevant ones)
  say why it is the way it is. The code doesn't say that. `git log --follow` on the main files gives the commits,
  whose messages often name the task (`(HE-77)`).

If you can start sub-agents, give the wide reading to them, so that you keep your context for writing. Give each
sub-agent one area, the commit, and the questions you need answered. Ask it to return facts with `path:line`
references and short copied excerpts, not prose. Check each fact that goes into the guide against the code yourself.

### 3. Propose before you write

Show the user, in the thread:

- the **outline**: the pages, with one line each about what the page teaches;
- the **objectives** (see "Objectives" below), with which are core.

Then stop and wait. The user corrects the scope here, where a change costs little. If the subject needs more than
nine objectives, it is too big: propose two or more subjects instead, and say which one to start with.

### 4. Write

Copy `template/` and fill it in. Follow the rules below. Write the pages in MDX (the folded answers use `<Details>`),
except `objectives`, which is plain Markdown.

In MDX, `<` and `{` in ordinary text start a component or an expression, and the page is rejected. Put every `<tag>`,
`</tag>`, `{…}` and `a < b` that isn't in a code block inside backticks (`` `</a2ui>` ``). Code blocks are safe.

### 5. Publish

Do the checks in `checklist.md`, then call the docs server's `publish_document`:

- **slug**: `learning-<project>-<subject>` in lowercase with hyphens, for example
  `learning-state-machines-roadbook-language`. Use the same slug for every later version.
- **title**: `<Subject> (<project>)`, for example `Roadbook: the language (state-machines)`.
- **folder**: the project's name, as the board shows it.
- **labels**: `learning`, and the project's name.
- **message**: what this version is (the first version, or what changed).

Fix every error and warning that `publish_document` returns, and publish again until it has none. An error on one page
rejects the whole version: publish all the pages again once it is fixed.

### 6. Hand over the objectives

- **With the board's learning tools**: call `learning_set` with the guide's slug (`guide`), the commit (`commit`) and
  the `objectives`, each with the same id as on the `objectives` page:
  `{ "id": "O1", "text": "…", "core": true, "refs": ["<path>", "<symbol>"], "kinds": ["predict", "read"], "check": "<command>" }`.
  `core` is `false` for an extra objective, the kinds are in lowercase, and `check` is `null` when only reading
  checks it. In the subject's own thread, that is all. In another task, also give the subject's name as `subject`:
  if the board answers that there is no such subject, the `objectives` page is the hand-over, and the subject's
  thread registers it at its first sitting.
- **Without them**: the `objectives` page is the hand-over. Don't create a `record` page. The `learning-quiz` skill
  creates it at the first sitting.

### 7. Tell the user

Give the guide's URL, one line on each page, and how to be quizzed. In the subject's own learning thread, the quiz
is next, in this thread: say so, and start it with the `learning-quiz` skill when the user says they're ready (or at
once, if they asked for that). Elsewhere: "start the quiz with `/learning-quiz <subject>`, in this task or in a new
scratch task of the project", or, on a board with the Learn page, from the subject there. Ask them to comment on the
guide in Docs (select text and comment) if something is unclear or wrong.

## The rules

- **Start from what it does, not from the file tree.** The reader wants to know what happens (when a chart runs, when
  a message arrives) and then where that happens. A page that starts with a list of folders is wrong.
- **Nothing from memory.** Every statement about behaviour comes from code that you read, or a command that you ran,
  in this session. Copy excerpts exactly, and give their path, lines and commit above them:
  `` `packages/a2ui/src/check.ts:12-30` at `a9e79be` ``. Output that you show is real output, copied from a command
  that you ran. If you couldn't run it, don't show output.
- **Say why.** Each idea gets its reason: the design note, the task that added it, what it replaced, or the problem
  it prevents. If you can't find the reason, say that you can't find it. Don't invent one.
- **Objectives are things the reader can do**, not topics. "Given a chart and a run of events, say which state it
  ends in", not "understand transitions". See "Objectives" below.
- **A page reads in ten minutes**: about 1,500 words including code. Split a longer page.
- **Diagrams where structure matters**, as Mermaid blocks (` ```mermaid `). Use the project's own diagram export if it
  has one.
- **Excerpts are short.** Show the 5 to 30 lines that matter, not whole files. Cut with `…` and say so.
- **Republish, don't rewrite.** When the user comments or the code changes, publish a new version of the same
  document (same slug). The user can edit the document on the board, so read its latest pages (`get_document`,
  `read_page`) before you publish again, and keep their changes. Use `mode: "merge"` when you change only some pages,
  so the `record` page that the quiz keeps is not lost.
- **Plain language.** Short sentences. Define each term the first time you use it. Don't use a term the code doesn't
  use when the code has one.

## Objectives

An objective is one thing the reader can do. There are five to nine for each subject.

- **id**: `O1`, `O2`, … An id never changes and is never used again. A retired objective keeps its id and is marked
  retired; a new one gets the next free id.
- **text**: starts with a verb the reader does: say, predict, find, fix, write, explain, choose. It is specific enough
  that two people would agree whether an answer shows it.
- **core** or **extra**: the subject is known when every core objective is solid. Make most of them core. Extra is for
  useful knowledge beyond the subject's purpose.
- **where**: the files, symbols or lines in the code that the objective is about.
- **kinds**: which kinds of question can test it, from Pick, Read, Predict, Find, Fix, Write and Explain (the
  `learning-quiz` skill defines them). Predict, Fix and Write are the **applied** kinds. Include an applied kind when
  the project has a way to check the answer by running something, and name that way (a test command, a type check, a
  CLI). Each objective has at least two kinds.

Good: "Given an A2UI Express block, say whether the board draws it, and if it doesn't, what the thread says (Predict,
Read; checked with `pnpm --filter @huntaway/a2ui test`)". Bad: "Understand A2UI checks".

The objectives appear twice: as a short list on `index`, and in full on the `objectives` page, in the table format
that `template/objectives.md` gives. The quiz reads that table, so keep its columns.
