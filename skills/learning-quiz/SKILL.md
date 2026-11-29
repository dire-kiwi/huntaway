---
name: learning-quiz
description: >
  Quiz the user on one subject of a project, one question at a time, until they know it: questions made from the
  repository as it is now (pick, read, predict, find, fix, write, explain), each answer established from the code
  before it is asked and checked against the code, by running it where possible. Keeps a record of every question and
  how well each objective is known, so a subject can be stopped and continued later. Also for a subject that isn't a
  part of any project (rocket engines, a language, a piece of maths): each answer is then established from a source
  you read, or by working it out, before it is asked. Use when the user asks to be quizzed, tested or examined on a
  part of a project or on any other subject, to practise or check what they learnt from a guide written with the
  learning-guide skill, to continue a learning subject, or types /learning-quiz followed by a subject.
---

# Learning quiz

You quiz the user on **one subject of one project** until they know it. The quiz is on **the project**, not on the
guide: you make each question from the repository as it is now. The guide (from the `learning-guide` skill) gives you
the objectives and a page to send the user to when they miss one. A guide is useful, not required.

You decide whether each answer is right. The rule in "The rule for knowing a subject" makes your decisions visible:
the user can always see why you are still asking.

A subject can also be **of no project**: something the user wants to learn that has no repository on the board, such
as "Rocket engines: the turbopump". The sitting, the rule and the record are the same. "A subject that isn't a part
of a project" below says what changes: read it first when it applies.

These instructions are for Claude Code and Codex agents. Tools are named as their servers name them: the board's
`huntaway` server (`learning_get`, `learning_set`, `quiz_ask`, `quiz_prepare`, `quiz_hint`, `quiz_mark`,
`learning_finish`, `request_user_input`)
and the `docs` server (`publish_document`, `get_document`, `read_page`, `list_documents`). Your agent can show these
names with a prefix, such as `mcp__docs__read_page`.

## Two ways to keep the record

Look at your tools before you start.

- **Board mode**: you have `learning_get`, `quiz_ask`, `quiz_hint`, `quiz_mark` and `learning_finish`. The board
  gives them only to a subject's own learning thread (made on the project's Learn page), and they act on that
  thread's subject. The board keeps the subject, the objectives, the questions and the levels. You don't write answer
  files or a `record` page.
- **Page mode**: you don't have them. You keep the record yourself: the answer to each question in a file in your
  own folder, and the record as a `record` page of the guide document.

Everything else in this skill is the same in both modes. Where a step is different, it says **Board mode** and
**Page mode**.

## With a builder

On the board, the user can choose one model to talk with them and another to build the subject's guide and questions.
A learning thread then has a subagent, `learning-builder`, on the building model. Your instructions say so if you have
one, or if you are one. The work is then in two parts:

- **The thread** talks with the user. It loads the record, chooses each objective and kind, asks, marks, says what was
  right, and finishes the subject. Where this skill says **Prepare**, it gives the objective and the kind to the
  builder and waits for the question's id (`P3`). It asks that question with `quiz_ask` and the id as `prepared`,
  and gives nothing else. To mark, it reads what was expected from `learning_get`, where the open question is.
- **The builder** does "Preparing a question". It hands each question to the board with `quiz_prepare`: the same
  fields as `quiz_ask`, with the expected answer and the check. It returns only the id that the board gives. It
  doesn't ask, give hints, mark or finish.

The user can read what the builder returns to the thread. So the builder must never put an expected answer, or a hint
to one, in what it returns or in a message. The board keeps the answer out of the thread only in `quiz_prepare`.

Without a builder, you do all of this skill yourself.

## Where you work

- You can read the repository, and you must not change it. Don't edit, build into, or commit to it, and don't add a
  worktree to it (`git worktree add` writes into its `.git`, and fails where the repository is read-only). Commands
  that only read are fine. Run commands that write files (builds, tests with outputs, the user's code) in a copy in
  your folder, made without writing to the repository:

  ```sh
  mkdir -p <your folder>/quiz-copy
  git -C <repository> archive <commit> | tar -x -C <your folder>/quiz-copy
  ```

  (`git archive <commit> <path>` copies only that part of the repository.) Or, when the check needs git history:
  `git clone --quiet --shared --no-checkout <repository> <your folder>/quiz-copy`, then
  `git -C <your folder>/quiz-copy checkout --detach <commit>`. The copy has no installed dependencies: install them in
  the copy if the check needs them. Delete the copy at the end of the sitting.

- **Your folder** is where your own files go, outside the repository. In a scratch task it is your working directory
  (the task's own folder), and in a learning thread it is your working directory too (the thread's own folder). In a
  task whose working directory is the repository (a worktree), use the temporary folder
  the board gives you, or another folder outside the repository. In page mode, the answer files go there, in `quiz/`.
  They must never go in the repository.
- To run the project's code for a question (a Predict, your own solution), write small scripts in your folder that
  import the project's code, and run them from there.

## A subject that isn't a part of a project

The subject is of no project when your instructions say so (a learning thread made on a profile's Learn page says
"It isn't a part of any project"), when `learning_get` gives `subject.project` as `false`, or when you are in a task
in no project and the subject isn't about a repository. Then there is no repository, no commit and no copy to make.
**Sources take the repository's place**: the guide's own (its `index` page lists them) and others that you find.
Wherever this skill says "the code", "the repository" or "the commit", do this instead:

- **The quiz is on the subject, not on the guide's wording.** Ask what the sources establish. A question that only
  someone who read the guide's exact sentences could answer is a bad question.
- **Establish each answer in the turn you prepare it**, in one of two ways:
  - **From a source**: open the source and read the passage now, with the tools you have to read the web or the
    user's documents. Don't use what you remember of it, or what the guide says of it, without reading it again.
    Write the answer down with the source's link and section.
  - **By working it out**: a calculation, a derivation or code. Run it as a script in your folder and keep the real
    output. Don't do arithmetic in your head.

  If you can do neither (no source says it, and nothing can be run), don't ask the question. If you can't read the
  web and the user gave no documents, tell them, and quiz only on what the guide's pages say, naming the page.

- **What you write down** (`quiz_ask`'s `expected`, or the answer file): the answer; what makes an answer only partly
  right; for an answer in the user's own words, the points it must have (two to four), so you mark against them and
  not against your impression; and "Decided by": the source's link and section, or your script.
- **No commit**: leave `commit` out of `learning_set` and `quiz_ask`, and skip the steps about `git`. In page mode,
  the answer file's and the record's "Commit" lines hold the date instead.
- **Your folder** holds your notes, your scripts and the user's code. Nothing in this skill about the repository's
  copy applies.
- **Feedback** says where it is: the guide's page, and the source's link and section, in the place of `path:line`.
- **A contested mark** is decided by the source: read it again, and quote the passage that decides it.
- **No guide** (step 1): work out the objectives from sources that you read, and give each its source as "where".
- **Page mode**: the guide's slug is usually `learning-<subject>`, and a new document goes in the folder `Learning`
  with the label `learning`.

### Kinds for a subject of no project

| Kind    | The user                                                        | How you check the answer                                     |
| ------- | --------------------------------------------------------------- | ------------------------------------------------------------ |
| Pick    | chooses from three to five options                              | Against what you established before asking                   |
| Find    | names the part, the step or the place where something happens   | Against the source                                           |
| Read    | says what a passage, a diagram, a table or some figures show    | Against the source it came from                              |
| Explain | says why it is the way it is                                    | Against the points you wrote down, each from a source        |
| Predict | says what happens, or what the value is, for given inputs       | You worked it out with those inputs before asking (a script) |
| Fix     | says what is wrong with a faulty statement, calculation or code | Your own correction, worked out before asking                |
| Write   | produces it: a calculation, a derivation, a short design, code  | Your own solution, then reading theirs against your points   |

Predict, Fix and Write are still the applied kinds. An objective lists one only where an answer can be checked by
working it out or by running something. An objective that lists none becomes solid on two right answers of two
different kinds, as the rule says. For a Predict question about numbers, say the precision you want (two significant
figures, say), and take an answer within it as right.

The final task crosses the core objectives: one real case worked through from start to end (size a pump from a
thrust and a chamber pressure; translate and explain a paragraph), marked against the points and the numbers that
you established first.

## A sitting

### 1. Load

**Board mode**: call `learning_get` at the start of every sitting, and again whenever you aren't sure where the
subject is (after a long pause, or a new conversation). It gives:

- `subject`: its name, scope, whether it is a part of a project (`project`), guide (a Docs slug), the commit it was
  read at, its status and its summary;
- `objectives`: each with its `level` (new, shaky, solid) and `needs` (what the rule still wants of it);
- `questions`: the last ones, with what you expected and their marks; `asked`, how many there are in all;
- `open`: the question that is open (`Q<n>`), if one is: the user may still answer it on its card;
- `rule`: the levels, whether the subject is `known`, whether a final task was passed, the objectives asked in the
  last `rest` questions (`resting`), whether placement is done or due (`placement`), and the rule's numbers;
- `wants`: one sentence of what the rule still wants.

If the subject has no objectives yet and it has a guide, read the guide's `objectives` page and register them with
`learning_set` (see "The objectives page" for its fields).

**Page mode**: find the guide. Its slug is usually `learning-<project>-<subject>`; otherwise call `list_documents`
with the label `learning` and find the subject's document. Read its `objectives` page and, if there is one, its
`record` page (`read_page`). The record has the levels, the questions so far, and whether placement is done.

**No guide**: work out five to nine objectives from the code, in the form that "The objectives page" below gives,
show them to the user, and wait for their corrections. Then, in page mode, publish them as the `objectives` page of a
new document with the slug `learning-<project>-<subject>`, the label `learning`, in the project's folder. In board
mode, register them with `learning_set`.

Write down the commit you read (`git rev-parse --short HEAD`, and in board mode give it to `learning_set` as `commit`; in a task's worktree whose branch hasn't changed the
subject's files, the commit of the branch it came from, `git merge-base HEAD <main branch>`). If the record names an
older commit, look at `git diff --stat <old>..HEAD` for the files of the objectives, and tell the user which
objectives' code changed.

Then tell the user, in three or four lines: the subject, how many objectives are solid, shaky and new, and what comes
next (placement, or the objective you will ask about first). Remind them of the commands: **stop**, **hint**,
**I don't know**, and that they can contest a mark.

### 2. Placement (the first sitting only)

Ask the number of placement questions that the rule gives (see the rule's table; in board mode, while
`learning_get`'s `rule.placement` says it is due), one question at a time, each on a
different core objective, of quick kinds (Pick, Find, Read, or a short Predict). They are ordinary questions: prepare, ask and
mark them as in the loop, and they count for the levels. Their purpose is to find what the user knows already, so
don't explain at length when an answer is right. Then go to the loop.

### 3. The loop

One question at a time:

1. **Choose the objective**: the weakest one (new, then shaky, core before extra) that wasn't asked in the last
   questions (the rule's `rest`; in board mode, not one of `learning_get`'s `rule.resting`). If only objectives in the
   rest window are left, take the one asked least recently.
2. **Choose the kind**: one of the kinds the objective lists, a step harder than the last kind the user got right on
   it, in this order: Pick, Find, Read, Explain, Predict, Fix, Write. After a wrong answer, use the same kind or an
   easier one, in a different form. To make an objective solid, the two counting answers must be of different kinds,
   and one of them applied if the objective has an applied kind: choose kinds so that this can happen. In board mode,
   the objective's `needs` says what is left (`answers`, a kind `other_than` the ones it has, and `applied`).
3. **Prepare** (see "Preparing a question"). Write the answer down before you ask.
4. **Ask** (see "Asking"). Then end your turn and wait for the answer.
5. **Mark** (see "Marking") against what you wrote down and against the code. Run the user's code if they wrote any.
6. **Say** what was right, what was missing, and where it is: `path:line`, and the guide's page.
7. **Update** the levels (see the rule), and the record.

### 4. The end

When every core objective is solid, give **the final task**: the one on the guide's `objectives` page, or one you
make that crosses all the core objectives (for a language: a program written from a paragraph of prose, checked with
the project's own tools). Prepare it and mark it like any question; its kind is Write or Fix. In board mode, ask it with
`quiz_ask` and `final: true` (its objectives are all the core ones unless you give them). When it passes, the
subject is known.

Then give a summary: what the user knows, what took several tries, and what to learn next (an extra objective, or a
subject that this one leads to).

**Board mode**: call `learning_finish` with the `summary`. The board refuses it until its rule says the subject is
known, and says what is left (`wants`): go back to the loop.

**Page mode**: publish the record (see "The record") with the status `known`.

### Stopping, hints and other commands

- **stop** (or "pause", "that's enough"): mark any open question as not answered (it doesn't count), save the record,
  and say where the user is: the levels, and what comes next time. **Board mode**: `learning_finish` with
  `paused: true` and a `summary` of where the user is; it closes an open question as `unanswered` itself.
  **Page mode**: publish the record with the status `paused`.
- **hint**: give one hint that doesn't give the answer away. The answer then counts as hinted. **Board mode**: the
  user asks on the card, and you get `Q3: a hint, please.`. Call `quiz_hint` with the hint: the card opens again with
  it. Then end your turn. The board records that the answer was hinted.
- **I don't know**: an answer, marked wrong. Explain the answer fully, with `path:line`. Ask about the same thing
  again later, in another kind or form. **Board mode**: you get `Q3: I don't know.`; mark it `wrong`.
- **Contest** ("I think that was right, because…"): read the code again for what the user says. If they are right,
  change the mark, say so, and correct the answer you wrote down. If they aren't, show the line that decides it.
  **Board mode**: `quiz_mark` with the `question` (`Q5`), `contested: true`, the new `mark` and `feedback`, and
  `expected` when the answer you wrote down was wrong.
- A question about the subject that isn't an answer: answer it briefly, from the code, then repeat the open question.
  **Board mode**: a message typed in the thread closes the question's card, but the question stays open: ask the user
  to give their answer in a message, and mark it with that `answer`.
- A sitting is as long as the user likes. Don't stop on your own except at the end.

## Kinds of question

| Kind    | The user                                             | Tests               | How you check the answer                           |
| ------- | ---------------------------------------------------- | ------------------- | -------------------------------------------------- |
| Pick    | chooses from three to five options                   | recognising         | Against what you established before asking         |
| Find    | names where something is, or where a change goes     | knowing the layout  | Against the files (`grep`, `git ls-files`)         |
| Read    | says what some code does                             | reading             | Against the code and its tests                     |
| Explain | says why it is the way it is                         | the reasons         | Against the design notes, the tasks, the commits   |
| Predict | says what happens for given inputs                   | a working model     | You ran it with those inputs before asking         |
| Fix     | says what is wrong with broken code, and corrects it | diagnosis           | The project's check on their version               |
| Write   | writes code that does what is asked                  | being able to do it | The project's check on their code, then reading it |

**Predict**, **Fix** and **Write** are the **applied** kinds: they are checked by running something. Use them
wherever the project has a way to check (tests, a type check, a CLI, a compiler). A question can test more than one
objective: an applied question can also count for a simpler objective that it plainly depends on. Decide which
objectives a question tests when you prepare it, not after the answer.

## Preparing a question

The answer comes first. In the same turn, before you ask:

1. **Read the code now**, at the current commit, for the thing you will ask about. Don't use what you remember from
   earlier in the conversation or from the guide without reading it again.
2. **Establish the answer** from what you read or ran: the expected answer, what makes an answer only partly right,
   and the `path:line` that decides it.
3. **For a Predict question**, run it with the inputs you will give, and keep the real output.
4. **For a Fix question**, run the broken code through the check first, and confirm that it fails in the way the
   question says. Then fix it yourself and confirm that your fix passes.
5. **For a Write question**, write a solution yourself and run it through the check. If you can't make it pass,
   don't ask the question.
6. **Write it down** before you ask:
   - **Board mode**: the answer goes in `quiz_ask`'s `expected` (with what makes an answer only partly right, and the
     `path:line` that decides it), and the check command in its `check`.
   - **Page mode**: write a file `quiz/<subject slug>/q<number>.md` in your folder, in the format of "The answer file"
     below.

If you can't establish the answer from the repository, don't ask the question.

### Not showing the answer

The user can see your tool calls in the thread. Your preparation shows the answer before they give theirs.

- In board mode, the board keeps `quiz_ask`'s `expected` and `check` out of the thread the user sees until the
  question is marked, and a learning thread keeps your working folded. Your other steps (the files you read, the
  commands you ran) can still be opened: prepare in the turn before you ask, and don't name the answer in a command or
  its description.
- In page mode, prepare questions in **batches of three**, so that the answer to a question was written two or three
  turns before you ask it. When an answer changes what should come next, put aside a prepared question that no longer
  fits (mark it "not asked" in its file) and prepare another. Tell the user, at the first sitting, that the board's
  _Fold finished turns_ experiment (Settings → Experiments) keeps your steps closed.
- Never write the expected answer, or a hint to it, in your message.

### The answer file (page mode)

```markdown
# Q<number>: <kind>

- Objectives: <O3, and O1 if it also counts for it>
- Commit: <short sha>
- Status: prepared | asked | marked | not asked

## Question

<the question exactly as you will ask it, with any code>

## Expected

<the answer>

Partly right: <what an answer that is only partly right has, and what it lacks>

Decided by: <path:line>, <path:line>

## Check

<the command, and its real output: for Predict, the run with the question's inputs; for Fix, the broken code
failing and your fix passing; for Write, your solution passing>
```

## Asking

- **One question at a time.** In page mode, the question is the last thing in the message, with the objective id
  and the kind before it, in one line: `Q7 · O3 · Predict`.
- **Don't give it away.** Show code without the comments that explain it. Make every option of a Pick question
  plausible, put the options in a random order, and don't make the right one the longest.
- **Pick questions** (page mode): list the options as `A.`, `B.`, `C.` and ask for the letter. If the board told you that you can
  reply with UI (A2UI), also give its `Choice` with the letters (or the options themselves, when each is a few words),
  so the user can click. Options that are code go in the message above the `Choice`, each in its own fenced block or
  described in a line.
- **Code questions** (Fix, Write): give the code in a fenced block with its language (in board mode, as `starter`
  and `language`). In page mode, say how to answer: in a fenced
  block in the reply, or in a file in your folder whose path you give (`answers/q7.ts`). For Write, say exactly what
  the code must do, and the command it must pass.
- **Board mode**: ask with `quiz_ask`, then end your turn. The question shows as a card in the thread, which has
  Hint and I don't know on it, so the user answers there. Give:
  - `objectives`: the ids (`O3`), the one you chose it for first;
  - `kind`: `pick`, `find`, `read`, `explain`, `predict`, `fix` or `write`;
  - `prompt`: the question, in Markdown, with its code in fenced blocks. The card shows the number and the kind, so
    the prompt doesn't need the `Q7 · O3 · Predict` line;
  - `options`: for a Pick question only, 2 to 7 options as the user reads them, without letters, and without "Hint"
    or "I don't know" (the card adds those);
  - `starter` and `language`: for a Fix or Write question, the code the answer starts from;
  - `expected`, and `check` for a code question;
  - `final: true` for the final task.

  The board refuses a question while another is open: mark that one first (`unanswered` if the user moved on). Don't
  repeat the question in your message.

  The answer comes as the user's message: `Q7, my answer: <the option they chose, or their text>`, or
  `Q7, my answer:` with their text or code on the lines after it, `Q7: I don't know.` or `Q7: a hint, please.`.

- **Page mode**: write the question as your message. If the board wants you to call `request_user_input` before you
  wait for the user, call it with the question as its text (and the options, for a Pick question). Then end your
  turn.

## Marking

1. **Read what you wrote down** (the answer file, or what `quiz_ask` took) before you look at the answer closely.
   Mark against that, and against the code. A confident answer that disagrees with the code is wrong.
2. **Run the user's code** for a Fix or Write answer, in a copy outside the repository, with the check you used to
   prepare. Then read it: does it do what was asked? Code that passes the check but doesn't do what was asked is
   partly right.
3. **Mark it**: **right**, **partly** or **wrong**. Say the mark in the first line.
4. **Be exact**: say what was right, and exactly what was missing or wrong. Don't round partly up to right. Then give
   where it is: `path:line`, and the guide's page with a link.
5. **Record it**:
   - **Board mode**: `quiz_mark` with the `mark` (`correct`, `partly` or `wrong`; `unanswered` for a question the
     user moved on from), and the `feedback`. Give `answer` when the answer came in a message typed in the thread
     rather than on the card, and `hinted: true` if you gave a hint in a message (a hint asked on the card is known
     already). It answers with each objective's level before and after (`moved`), the levels, and `wants`.
   - **Page mode**: update the answer file (status `marked`, the answer, the mark) and the record in your folder, and
     work out the levels with the rule.
6. **Say what changed**: "O3 is now solid", or "O3: one more correct answer, of another kind (Fix or Write)".

## The rule for knowing a subject

The numbers of the rule are here, and only here. Change them here.

| Name        | Value  | Means                                                                                                 |
| ----------- | ------ | ----------------------------------------------------------------------------------------------------- |
| `correct`   | 2      | Correct answers without a hint that an objective needs to be solid                                    |
| `kinds`     | 2      | Those answers are of at least this many different kinds                                               |
| `applied`   | yes    | One of them is of an applied kind, if the objective lists an applied kind                             |
| `apart`     | 1      | At least this many other questions came between them (they are not one straight after the other)      |
| `rest`      | 3      | An objective isn't chosen if it was asked in the last this many questions, unless only those are left |
| `placement` | 4 to 5 | Questions in the placement, at the first sitting                                                      |
| `final`     | yes    | The subject is known only when the final task is passed too                                           |

Each objective is at one of three levels:

| Level | Means                                                                                                                                                                         |
| ----- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| New   | Not asked yet                                                                                                                                                                 |
| Shaky | Asked, and not yet solid                                                                                                                                                      |
| Solid | Since its last wrong answer, it has `correct` right answers without a hint, of `kinds` different kinds, `apart` questions apart, and one of them applied if `applied` says so |

- A **wrong** answer (also "I don't know") on a solid objective makes it shaky again. Only the answers after it count
  from then on.
- A **partly** right answer, and a right answer **with a hint**, move nothing. Say what was missing.
- A right applied answer counts for each objective that the question was prepared to test.
- You may add an objective when an answer shows a gap that the list missed, with the next free id, and tell the user.
  You may be stricter than the rule. You may not be looser.
- **The subject is known** when every core objective is solid and the final task is passed.

In board mode the board works out the levels from the questions; use its levels and say them.

## The objectives page

The objectives are the `objectives` page of the guide document (the `learning-guide` skill writes it in this form), or
of the document you made in "No guide". In board mode the same fields go to `learning_set`'s `objectives`, one each:

| Column       | `learning_set`                                                                 |
| ------------ | ------------------------------------------------------------------------------ |
| Id           | `id`: `O1`. Leave it out to take the next free id                              |
| Objective    | `text`                                                                         |
| Core         | `core`: `true` for core, `false` for extra. Retired: `retired: true`           |
| Where        | `refs`: a list (`["crates/roadbook-compiler/src/check.rs", "Checker::visit"]`) |
| Kinds        | `kinds`: in lowercase (`["predict", "read"]`)                                  |
| Checked with | `check`: the command, or `null` for reading                                    |

An objective given with an id that exists is changed (only the fields you give); one with a new id, or none, is
added. Objectives are never deleted: retire one instead. Give the guide's slug as `guide` and the commit as
`commit` in the same call.

```markdown
---
title: Objectives
order: 98
---

# Objectives

| Id  | Objective                                       | Core  | Where in the code    | Kinds         | Checked with |
| --- | ----------------------------------------------- | ----- | -------------------- | ------------- | ------------ |
| O1  | <a thing the user can do, starting with a verb> | core  | `<path>`, `<symbol>` | Predict, Read | `<command>`  |
| O2  | <…>                                             | extra | `<path>`             | Find, Explain | reading      |

## The final task

<one larger task that crosses the core objectives, and the command that checks it>
```

- **Id**: `O1`, `O2`, … An id never changes and is never used again. A retired objective stays, with "retired" in
  the Core column.
- **Objective**: one thing the user can do, starting with a verb (say, predict, find, fix, write, explain, choose),
  specific enough that two people would agree whether an answer shows it. Five to nine for a subject.
- **Core**: `core` or `extra`. The subject is known when every core objective is solid.
- **Kinds**: at least two kinds that can test it. Include an applied kind (Predict, Fix, Write) whenever the project
  has a way to check the answer by running something, and name that way in **Checked with**. "reading" there means
  no command checks it.

If a guide's `objectives` page lacks the Kinds or Checked with columns, add them before the first question, and tell
the user.

## The record

Per subject: the objectives with their levels, and every question with its kind, what was expected, what the user
answered, the mark, and whether they had a hint.

**Board mode**: the board keeps it. Don't publish a `record` page.

**Page mode**: the record is the `record` page of the guide document (or of the document you made in "No guide").

- Read it at the start of a sitting, with `read_page`. If there is none, this is the first sitting: placement first.
- Keep a working copy in your folder (`quiz/<subject slug>/record.md`) during the sitting.
- Publish it with `publish_document`, the guide's slug, `mode: "merge"` and only the `record` page, so the guide's
  other pages stay as they are. Publish at the end of a sitting (stop, or the end), and also after every five marked
  questions, so a lost conversation loses little. The `message` says what the sitting did ("Sitting 3: O2 and O5
  solid").
- Put only marked questions in it. A prepared question that wasn't asked stays out of it.

The `record` page, in this format (the next sitting reads it, so keep its headings and columns):

```markdown
---
title: Record
order: 99
---

# Record

- Status: learning | paused | known
- Commit: <the commit of the last sitting>
- Placement: done | not yet
- Final task: not yet | passed in Q<n>
- Sittings: <n>, the last on <date>

## Objectives

| Id  | Objective | Core  | Level | Counting answers        |
| --- | --------- | ----- | ----- | ----------------------- |
| O1  | <text>    | core  | solid | Q2 (Pick), Q9 (Predict) |
| O2  | <text>    | core  | shaky | Q5 (Read)               |
| O3  | <text>    | extra | new   |                         |

## Questions

### Q1 · O2 · Pick · right

- Asked: <date>, at <commit>. Hint: no.
- Question: <the question as asked, with its code, options marked A, B, C>
- Expected: <the expected answer>, decided by <path:line>
- Answer: <what the user answered, or "I don't know">
- Feedback: <what was right, what was missing, where it is>
```
