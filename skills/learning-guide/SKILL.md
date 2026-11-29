---
name: learning-guide
description: >
  Write a guide that teaches the user one subject of a project whose code they didn't write (agents did): what it
  does, how it works, the real code in editors the reader can explore and change, a walkthrough, exercises, and a list
  of objectives that the learning-quiz skill then tests. Also for a subject that isn't a part of any project (rocket
  engines, a language, a piece of maths), written from sources you find and read. Publishes it to the Huntaway board,
  on the subject's own page, and answers the questions the reader asks on it. Use in a learning subject's thread when
  the subject has no guide, when the user asks for a guide, a tutorial or study notes on it, asks a question on the
  guide, or types /learning-guide.
---

# Learning guide

A guide is documentation on **one subject of one project**, written for the project's owner. They didn't write the
code, and they want to understand it well enough to make decisions about it. The guide ends with a list of
**objectives**: things the reader can do when they know the subject. The `learning-quiz` skill quizzes the reader on
those objectives.

The guide is **on the board**, on the subject's page (its **Guide** tab), not a Docs document. The reader reads it
there, with the code in **editors** on the real files: they point at a name to see what it is, follow it to its
definition, and change the code to try something. They can select any text and **ask about it**: the question comes to
you, and your answer shows under that passage.

A subject can also be **of no project**: something the user wants to learn that has no repository on the board, such
as "Rocket engines: the turbopump". The steps are the same, and "A subject that isn't a part of a project" below says
what changes in each. Read that section first when it applies.

These instructions are for Claude Code and Codex agents. Tools are named as their servers name them: the board's
`huntaway` server (`learning_get`, `learning_set`, `guide_publish`, `guide_answer`, `list_tasks`, `get_task`,
`request_user_input`). Your agent can show these names with a prefix, such as `mcp__huntaway__guide_publish`. The
`docs` server (`get_document`, `read_page`) is only for reading a Docs document the subject refers to.

Beside this file:

- `template/`: the guide's pages, to copy and fill in. `template/README.md` says what each page is for, and shows the
  board's fences.
- `checklist.md`: the checks to do before each publish.

## Before you start: what you have

1. **The subject's thread.** You have `guide_publish` only in a subject's own learning thread (made on the project's
   Learn page). If you don't have it, you can't publish a guide from here: tell the user to make the subject on the
   project's Learn page (**New subject**), which starts its thread, and stop. `learning_get` gives the subject's name
   and scope, its objectives, the guide's pages so far, and the questions on the guide that wait for your answer.
2. **Your folder.** Your working directory is the thread's own folder. The guide's pages are files in `guide/` there,
   and an exercise's starter is a file there too. Write there freely.
3. **The repository.** You can read it, and you must not change it. Never edit, build into or commit to the
   repository. Commands that only read (`git log`, `grep`, the project's own read-only commands) are fine. If a
   command writes files (a build, a test run with outputs), run it on a copy in your folder, made without writing to
   the repository (`git -C <repository> archive <commit> | tar -x -C <folder>`; not `git worktree add`, which writes
   into the repository's `.git`), or don't run it. To show the code working (worked examples, exercises), write small
   scripts in your folder that import the project's code, and run them from there.
4. **Interactive replies.** If the board told you that you can reply with UI (A2UI), you can ask the step 1 question
   as a short form. If it didn't, ask it as plain text.

5. **A builder.** On the board, the user can choose one model to talk with them and another to build the subject's
   guide and questions. A learning thread then has a subagent, `learning-builder`, on the building model. Your
   instructions say so if you have one, or if you are one. The thread does the steps that talk with the user: it asks
   (step 1), shows the proposal and takes the corrections (step 3), tells the user (step 7), and answers the
   questions asked on the guide (`guide_answer`). The builder does the rest: the survey (step 2), the outline and
   objectives of the proposal, steps 4 to 6, and a page changed and published again. Without a builder, you do every
   step yourself.

Write down the commit you read: `git rev-parse --short HEAD` in the repository. The commit's date is
`git log -1 --format=%cd --date=short <commit>`. The guide names this commit.

## A subject that isn't a part of a project

The subject is of no project when your instructions say so (a learning thread made on a profile's Learn page says
"It isn't a part of any project"), or when `learning_get` gives `subject.project` as `false`. Then there is no
repository and no commit. **Sources take the repository's place.** Wherever this skill says "the code", "the
repository" or "the commit", do this instead:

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
- **Step 4, writing**: an idea page has the same parts. In the place of the real code: the real thing, from a source: a
  quoted definition, a table of real figures, a diagram (draw it as Mermaid, or describe it and link to the source's
  figure: a guide can't show an image from another site). A worked example works one real case through with numbers.
  Where the subject has calculations, compute each number with a small script in your folder and show its real
  output: don't do arithmetic in your head. The walkthrough follows one thing from start to end (one engine start,
  one proof, one sentence parsed).
- **Editors**: there is no `repo:`. An editor is on a file in your folder (`work:`): a script that computes the
  worked example's numbers, which the reader can change and ask you to run; an exercise's starter. A page without
  code needs no editor.
- **Exercises** are things the reader works out: a calculation, a diagram to label, an argument to find the flaw in,
  a short piece of writing. Each says how the reader checks it: the answer in an `answer` fence, or a script.
- **Objectives**: "where" is the guide's page and the source (`engine-cycles`, `S2 §3.1`, or a link). See "Kinds for
  a subject of no project" in the `learning-quiz` skill for what each kind means here. Include an applied kind
  (Predict, Fix, Write) only where an answer can be checked by working it out or running it: a calculation you can
  script, or code. Name that check (`check`: the script's command in your folder), or leave it `null`.
- **Step 6**: give `learning_set` no `commit`.
- **A question on the guide** is answered from the source its passage came from: read it again, and name it.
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
- **The project's documentation**: READMEs, design notes, the plan, comments that give reasons. If the subject refers
  to a Docs document (`learning_get`'s `subject.guide`, a slug), read it with the `docs` server: it is a source, to be
  checked against the code like any other.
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

Copy `template/`'s pages into `guide/` in your folder and fill them in: one Markdown file to a page
(`guide/index.md`, `guide/<idea>.md`, `guide/walkthrough.md`, `guide/exercises.md`). A page's name is its file's name
without `.md`, and its title is its first `# heading`. Follow the rules below.

A page is GitHub's Markdown, with Mermaid diagrams in ` ```mermaid ` fences, and two fences of the board's own:
` ```editor ` (see "Editors") and ` ```answer ` (an answer the reader opens when they have thought: use it for
"Check yourself" and for an exercise's solution). It is not MDX: Docs' components (`<Details>`, `<Callout>`) aren't
drawn. An image is shown as a link.

### 5. Publish

Do the checks in `checklist.md`, then call `guide_publish` with `pages`, the pages in reading order by name:
`["index", "<idea>", …, "walkthrough", "exercises"]`. It reads `guide/`, checks every page, and makes them the
subject's guide.

It **refuses**, and says what to fix, when a page can't be read or an editor's file or lines aren't there: nothing is
published until every page is right. Fix every **warning** it returns too, and publish again until it has none.
Nothing changes in the guide until you call it: after any change to a page, publish again.

### 6. Hand over the objectives

Call `learning_set` with the commit (`commit`) and the `objectives`:
`{ "id": "O1", "text": "…", "core": true, "refs": ["<path>", "<symbol>"], "kinds": ["predict", "read"], "check": "<command>" }`.
`core` is `false` for an extra objective, the kinds are in lowercase, and `check` is `null` when only reading checks
it. The board shows them beside the guide, with how well the reader knows each.

### 7. Tell the user

Say, in three or four lines: the guide is on the **Guide** tab of this page; one line on each page; that they can
select any text to ask about it, and change the code in an editor to try something (their change is their own copy);
and that the quiz is next, in this thread. Start it with the `learning-quiz` skill when the user says they're ready
(or at once, if they asked for that).

## Editors

` ```editor repo:<path> lines=<first>-<last> ` is a code editor on a file of the project's repository, opened at
those lines (which are marked), with the file's language server: hovers, definitions, and what is wrong with what the
reader types. ` ```editor work:<path> ` is one on a file in your folder. Leave the fence empty. It also takes
`height=<lines>` (3 to 40), `title="…"` and `readonly`.

- **Use an editor for the code a section is about.** The reader sees the real file as it is now, around the lines you
  name, and can follow a name to where it is defined. Name the lines (`lines=`): an editor on a whole file with no
  place to look is a file dump. One or two editors to a section.
- **Use an ordinary fence for a few lines quoted in passing**, copied exactly, with `path:lines` above them, and for
  output and commands.
- **An exercise's starter is a file in your folder** (`exercises/<name>.<ext>`), shown with `work:`. Write it so that
  it stands on its own for the language server: import the project's code by a path that resolves from your folder,
  or keep it self-contained. Don't put the solution in it.
- **The reader's edits never change a file.** What they type in an editor is kept as their own copy in your folder:
  `edits/repo/<path>` for a file of the repository, `edits/work/<path>` for one of yours. The file itself stays as it
  was. Read their copy to see what they did.
- **Checking their work.** "Check my work" on an editor sends you a question on the guide that names the file and
  where their copy is. Run the exercise's check on their copy, in a copy of the project in your folder (never in the
  repository), and answer with what the check said and what to change (see below).
- `guide_publish` checks that each editor's file is there and has the lines you name. A file that moves or shrinks
  later shows as an error in the editor: publish the guide again when the code changes.

## Questions on the guide

The reader asks about a passage by selecting it. It comes to you as their message:

```text
A question on the guide, C3, on the page `checks`, about:

> the passage they selected

What they asked.

Answer with `guide_answer` (comment C3): your answer shows under that passage of the guide.
```

One asked in an editor names the file and lines instead, and where their copy of the file is if they changed it.
`learning_get` lists the questions still waiting (`guide_questions`): answer those at the start of a sitting.

- **Read the code the passage is about first.** The answer comes from the code, like the guide: with `path:line`
  where it helps.
- **Answer with `guide_answer`**, never in a message: the reader is on the guide, not in the thread. Write for
  someone reading the passage: a few sentences, a short code block if it shows the point. Markdown.
- **If the question shows the guide is unclear or wrong, fix the page too**, and publish again. Say in your answer
  that you changed the page.
- **It is not an answer to a quiz question.** If a quiz question was waiting, `guide_answer` opens its card again:
  end your turn without that question's answer or a hint to it.
- More said under a question comes as `More on the guide, C3, …`: answer it the same way.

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
- **A page reads in ten minutes**: about 1,500 words. Split a longer page (`guide_publish` warns of one).
- **Diagrams where structure matters**, as Mermaid blocks. Use the project's own diagram export if it has one.
- **Republish, don't rewrite.** When the reader asks or the code changes, change the pages that need it and publish
  again. Questions asked on a page stay under their passages as long as the passage is still there, so keep a passage
  that has a question unless it was wrong. When you rename a page or take one out, its questions go to the page that
  has their passage now, else to the first page: `guide_publish` says which moved (`questions_moved`).
- **Plain language.** Short sentences. Define each term the first time you use it. Don't use a term the code doesn't
  use when the code has one.

## Objectives

An objective is one thing the reader can do. There are five to nine for each subject.

- **id**: `O1`, `O2`, … An id never changes and is never used again. A retired objective keeps its id and is marked
  retired (`learning_set` with `retired: true`); a new one gets the next free id.
- **text**: starts with a verb the reader does: say, predict, find, fix, write, explain, choose. It is specific enough
  that two people would agree whether an answer shows it.
- **core** or **extra**: the subject is known when every core objective is solid. Make most of them core. Extra is for
  useful knowledge beyond the subject's purpose.
- **where** (`refs`): the files, symbols or lines in the code that the objective is about.
- **kinds**: which kinds of question can test it, from Pick, Read, Predict, Find, Fix, Write and Explain (the
  `learning-quiz` skill defines them). Predict, Fix and Write are the **applied** kinds. Include an applied kind when
  the project has a way to check the answer by running something, and name that way (`check`: a test command, a type
  check, a CLI). Each objective has at least two kinds.

Good: "Given an A2UI Express block, say whether the board draws it, and if it doesn't, what the thread says (Predict,
Read; checked with `pnpm --filter @huntaway/a2ui test`)". Bad: "Understand A2UI checks".

The objectives appear as a short list on `index`, and in full on the board (`learning_set`), which is the list the
quiz works from. The `exercises` page ends with **the final task**: one larger task across the core objectives, with
the command that checks it.
