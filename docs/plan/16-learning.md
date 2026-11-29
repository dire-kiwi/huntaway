# 16. Learning

HE-125, 29 November 2026. An agent teaches the user one subject, a part of a project or (HE-135) anything else, then
questions them on it until the board's rule says they know it. The plan was approved as a Docs document (`he-125-learning-guides-and-quizzes`,
version 3); this page is the area as built, and each task of the stack adds what it built:

| #   | Task   | What                                                                                                    |
| --- | ------ | ------------------------------------------------------------------------------------------------------- |
| 1   | HE-126 | The `learning-guide` and `learning-quiz` skills (`skills/`), and [the guide page](../guide/learning.md)  |
| 2   | HE-127 | This page's foundation: the contracts, the tables, `learning/` on the server, the rule, `learning.create` |
| 3   | HE-128 | The board tools (`learning_get`, `learning_set`, `quiz_ask`, `quiz_mark`, `learning_finish`), the card  |
| 4   | HE-129 | The thread's real prompt (`prompts/learning.ts`), the two skills built in and given to every learning thread |
| 5   | HE-130 | The web: a Learn page per project and per profile, New subject, a subject's page, the question card      |
| 6   | HE-135 | Subjects of no project: "Subjects of no project", below, and what it changed is marked HE-135 on this page |
| 7   | HE-134 | Two models: the thread's own, and one its guide and questions are built on (the `learning-builder` subagent) |

Everything is behind the `learning` experiment (Settings → Experiments) until the trial on Roadbook is done: every
`learning.*` RPC (and every method of `Learning`) is `Unavailable` (`what: "learning"`) while it is off.

## Subjects

**A project has as many subjects as the user likes, and each is learnt on its own**: its own thread, objectives and
record. Two subjects of a project can be under way at once, and removing one leaves the others whole (a test holds
this: `learning/Learning.test.ts`). A subject belongs to one profile, and to one of its projects or (HE-135) to none;
its name is unique among that profile's subjects of the project, in any case, or among its subjects of no project.

### Subjects of no project

HE-135. Not everything worth learning is a project on the board: "Rocket engines: the turbopump" has no repository. So
**a subject's project is optional**. One without (`project_id` null) is its profile's alone:

| Question              | A subject of no project                                                                                     |
| --------------------- | ----------------------------------------------------------------------------------------------------------- |
| Whose it is           | Its profile's (`profile_id`): `learning.create` takes `profile_id` in place of `project_id`                 |
| Its name              | Unique among its profile's subjects of no project, in any case. A project's subject may have the same name  |
| Its thread            | In no project: `threadKindOf` gives `{ _tag: "Learning", project_id: null, subject }`, the same row of every table below. Numbered with its profile's scratch tasks and keyed `S-<n>` (`TaskRepo`'s `familyTypes.scratch`, `keyLetter`'s `S`): no key letter of its own, since `L` may be a project's key |
| Where it works        | Its own folder, as any learning thread. There is no repository to read                                      |
| What its agent has    | The learning skills, in a folder of its own under its profile's (`profiles/<id>/agent-threads/<task id>`), and the global skills and MCP servers **its profile switches on** (a search server, say), as the profile's assistant has them (`AgentTools`' `Profile` scope with `learning`). Never the assistant's Google server. A scratch task in no project still has none |
| What it's taught from | Sources its agent finds and reads in the thread (the web, what the user gives it), and what it works out and runs in its folder: the prompt says so, and each skill has a section, "A subject that isn't a part of a project", for what changes (sources for the repository, a source list for the commit, what each kind of question means, and that an applied kind needs something that can be worked out or run) |
| `commit`              | Stays null: the prompt and the skills don't ask for one                                                     |
| An objective's `refs` | Where it is in its sources: the guide's page, a source's number and section, a link (the subject's page draws a link as one) |
| `learning_get`        | `subject.project` is `false` (it is `true` for a project's), which the skills read                          |
| `learning_set` by name | From a task of the same profile in no project (a scratch task that wrote the guide), among the profile's subjects of no project. A project's task doesn't reach it, nor it a project's subjects |
| On the web            | Made and listed on the profile's Learn page; its page is `/profile/<name>/learn/<subject>`                   |
| The `learning` event  | `project_id` null: the client counts it for the subject and the profile                                     |

Deleting a project still deletes its subjects (the column cascades); deleting a profile deletes all of its. A subject
doesn't move between a project and none: make another.

Decided here:

- **A null project, not a kind of subject.** Everything but where the facts come from is the same (the thread, the
  record, the rule, the card), so there is one table, one thread kind and one set of tools, and `project_id` says which.
- **The profile's Learn page is where they live**, and its New subject offers "No project" first: a project's subjects
  are made from the project's own page more often.
- **The skills, not the board, carry the difference in method.** The board can't check that an answer came from a
  source any more than that it came from the code; the prompt and the skills ask for it (a source read in this
  sitting, named with its link; never from memory alone), and the answer key is kept from the user the same way.

A subject's status is `learning`, `paused` or `known`. `known` is the rule's to give: `learning.update` (and task 3's
`learning_finish`) refuses it with `Invalid` until `decide` says the subject is known, and sets `known_at`. A subject
that was known and then had a core objective go back to shaky keeps its status; its levels and `known` in
`learning.subject` say how it stands now: `quiz_mark` never changes a subject's status (HE-128), so `known` says the
rule was met, and the levels say how it stands. `quiz_ask` on a `paused` subject makes it `learning` again.

## The thread

A subject's thread is a task row: `task_type` `learning`, in the subject's project (numbered and keyed as its tasks
are: `RB-12`) or in none for a subject of no project (HE-135: `S-3`), with `learning_subject_id` naming its subject,
`use_worktree` false, titled with the subject's name (pinned; renamed with it) and its scope as the description.
`threadKindOf` gives `{ _tag: "Learning", project_id, subject }` (`project_id` null for one in no project); a `learning`
row without a subject (none is made so) is taken as a scratch task. Its row in each table over the kind:

| Question                             | Learning                                                                                      |
| ------------------------------------ | --------------------------------------------------------------------------------------------- |
| On the board's columns (`isOnBoard`) | No. The web leaves it out of the columns, the tab counts, the sidebar's counts and the dependency pickers (`isLearningThread`, `packages/client`) |
| Statuses (`canMoveTo`)               | To do, In progress, Needs attention: a lasting thread, never reviewed, merged, done or parked |
| A run's end (`lastingOf`)            | `learning`: back to To do, never In review                                                    |
| Its first prompt (`isConversation`)  | The message: it's a conversation, like a pen's or a stack's thread                            |
| Where it works (`cwdOf`)             | Its own folder, `<data dir>/documents/<task id>`, which lasts as long as it                   |
| Writes without asking (`OWN_FOLDER`) | In its own folder (`Permissions.writesOwnFolder`), as a scratch task does: notes and answer files aren't shown to the user in an approval card. Anywhere else asks as the thread's mode says |
| Checkpoints (`Checkpoints.workDir`)  | Of its own folder, as a scratch task's                                                        |
| Has a merge (`ownFolderKinds`)       | No                                                                                            |
| A dependency, a start, a target      | Refused (`checks.ts`: it's never done, and has no branch)                                     |
| Workflows                            | Not run on it (`workflows/engine/start.ts`)                                                   |
| Its system prompt                    | `prompts/learning.ts` (`learningThread`, HE-129): "The prompt", below                        |
| Its skills (`AgentTools`)            | `learning-guide` and `learning-quiz`, built in, whatever the switches say: "Built-in skills", below |
| Its models                           | Its own (`tasks.model`, as any thread's) talks with the user; its subject's `build_model`, if it has one, builds the guide and the questions as a subagent: "Two models", below |

It reads the project's repository without changing it, as a scratch task in a project does: the prompt says so, and
the `learning-quiz` skill makes copies in the thread's folder for anything that writes. No worktree, so a subject
starts in seconds. One in no project has no repository: "Subjects of no project", above.

`learning.create` makes the subject and its thread in one transaction (a `task` and a `learning` event), then sends the
thread its start message as the user's (`learning/text.ts` `startMessage`: the subject, its scope, that it isn't a
part of a project when it isn't, its guide or "write one first"). A thread that can't start (a host run with `--no-agents`) waits in To do; the subject is made all the
same. `/new` in the thread starts a fresh conversation on the same subject: the record is in the tables.

`learning.remove` deletes the thread first (`TaskDeletion`: its agent stopped, its folder and rows gone), then the
subject with its objectives and questions. A thread deleted some other way (`tasks.delete`) leaves its subject with
`task_id` null.

### The prompt

HE-129. `learningThread` (`prompts/learning.ts`, the `Learning` row of `ownPrompt` in `agents/prompts/system.ts`) tells
the agent, in this order:

- who it is: it teaches the user one subject and questions them until they know it, in the subject's thread (its key
  and id); the subject (the thread's title) and its project (name, key, id, repository, which it reads); its working
  directory, the thread's own folder;
- that the board keeps the record outside the conversation, so it calls `learning_get` first in every sitting, even
  when the conversation seems to have it all (a `/new` or a compaction loses nothing);
- to work by `learning-guide` and `learning-quiz`, which the board gives the thread, in their board mode. An ACP agent
  is given no skills (HE-69), so it's told it hasn't them and works from the guide and the tools' descriptions;
- the learning tools, each in a line, as `mcp/tools/learning.ts` names them, with what ends a turn (`quiz_ask`,
  `quiz_hint`); how a card's answers arrive (`learning/text.ts` `answeredText`), and a typed reply given as
  `quiz_mark`'s `answer`; never the answer in a message before the mark; quiz questions only with `quiz_ask`;
- what it isn't: it doesn't change the project (no edits, commits, pushes, pull requests or worktrees; what writes
  runs in a copy in its folder), and hands code work to a task with `create_task`;
- HE-135, for a subject of no project (`project` null), in the place of what is said of the repository: that it isn't
  a part of any project, so there is no repository, and it teaches from sources it finds and reads in the thread and
  from what it works out and runs; no commit; that each skill has a section for such a subject; that what it says
  comes from a source it read, named with its link, or something it ran, not from memory alone; and that it doesn't
  look for a repository in the board's projects or change them. What a project's thread is told is word for word what
  HE-129 said;
- the board's tools (`boardTools`), and that it asks with `request_user_input` and never moves its thread.

- HE-134, with a builder ("Two models", below): after the skills, that the guide and the questions are built on another
  model, by the `learning-builder` subagent, what it gives the builder (the guide's proposal and writing, each
  question's preparing) and what stays its own (asking, marking, saying what was right); that the builder returns a
  prepared question's id, which it gives `quiz_ask` as `prepared`; and that it reads what was expected from
  `learning_get` once the user has answered or asked for a hint.

Goldens: "learning thread", "learning thread on an ACP agent", (HE-135) "learning thread in no project" and (HE-134)
"learning thread with a builder" in
`agents/prompts/fixtures/systemPrompts.ts`, and a test that each learning tool is named in it as its `Tool` is.

### Built-in skills

HE-129. The board ships the repository's [`skills/`](../../skills/) (`learning-guide`, `learning-quiz`) as **built-in
skills** (`agents/BuiltinSkills.ts`):

- **Where they're read from**: `ServerConfig.skillsDir`, a release's `skills/` beside its launcher
  (`scripts/package-server.sh` copies the folder, and fails a package without both `SKILL.md`s), else this checkout's
  `skills/`. Read once at the start with `discover` (the board's own checks for a skill source's skills); one that
  fails them is left out with a warning. In-process tests' boards (`ServerConfig.layerTest`) have none unless they give `skillsDir` (`checkoutDir`); a
  server from `scripts/test-server.sh` runs from the checkout and has them, so the browser checks of Settings → Skills
  and MCP leave out the skills that are `builtin`.
- **What they are**: global skills that aren't in the database. Each has the id `builtin:<name>` (the same on every
  host, so a profile's switch for it syncs by name like any other), `builtin: true` on the wire (`Skill.builtin`), its
  folder (`SkillRow.dir`), which a run's skills folder copies whole (the guide's `checklist.md` and `template/` with
  it), and no source.
- **Listed** in Settings → Skills and MCP under _Built into the board_, and in a project's _Global skills_ tagged
  "built in". **Read-only**: `updateSkill` and `removeSkill` refuse one (`ToolInvalid`); settings sync doesn't carry
  them as skills, only the profiles' switches for them.
- **Switched** per profile and per project as any global skill (`setSwitch` takes their ids), and **off** unless
  switched on: an ordinary task has one only where it's on.
- **Given to every learning thread** whatever the switches say: `LEARNING_SKILLS` are the thread's extra skills
  (`effective(inv, extra)`, as a review thread's `thread_tools.skills`), in a skills folder of its own
  (`agent-threads/<task id>`, deleted with the thread by `TaskDeletion`), so the project's other runs don't gain them.
  Its run's report of them isn't the project's to list (`recordSeen`). A thread in no project (HE-135) has the folder
  under its profile's, with what the profile switches on: "Subjects of no project", above.
- **A user's own skill of the same name wins**: a global one (the user's, or a source's) takes the built-in one's
  place in the global list (`AgentTools`' `globalSkills`), and a project's own takes a global one's, as before. A
  saved skill that replaces one copied whole leaves none of the copied files behind (`syncSkills`).

So adding this repository as a skill source (Settings → Skills and MCP → Add from git, subfolder `skills`), as phase 1
did, isn't needed on a board with this build; a source that has them still takes their place.

The skills were checked against the tools as HE-128 built them: `learning_get`'s fields, `learning_set`'s objective
fields (`core` a boolean, kinds in lowercase, `check` null for reading) and that only a learning thread has
`learning_get` while every task has `learning_set` for an existing subject, `quiz_hint`, `quiz_ask`'s `check` and
`final`, the card's own Hint and I don't know, the answers' messages, a typed reply closing the card, and
`learning_finish` paused closing an open question.

## Two models

HE-134. A subject has two models, so that a fast one can talk with the user while a stronger one does the reading and
writing (or the other way round):

| Model        | Kept                                         | Does                                                                                     |
| ------------ | -------------------------------------------- | ---------------------------------------------------------------------------------------- |
| The thread's | `tasks.model`, on the subject's thread       | Talks with the user: asks what the skills ask, shows proposals, asks each question, marks the answers, finishes |
| The builder's | `learning_subjects.build_model` (null: none) | Surveys the code, proposes the guide's outline and objectives, writes and publishes the guide, prepares each question with its answer and hands it to the board (`quiz_prepare`); decides a contested mark |

- **The thread's own** is its task's model, as any thread's: `NewSubject.model` sets it when the subject is made (blank:
  the project's, then the profile's, then the host's), and `tasks.update` changes it after (the picker beside the
  thread's message box).
- **The builder is a subagent of the thread**, `learning-builder` (`LEARNING_BUILDER`, `prompts/learning.ts`), not a
  thread or a run of its own. A Claude Code run of a learning thread whose subject has a `build_model` is launched with
  `--agents` (`agents/claude/launch.ts` `builderAgents`): the builder's description and prompt (`learningBuilder`), its
  `model` (an alias or an id, as `--model` takes them), `skills` (`LEARNING_SKILLS`, both in its context from the
  start: a subagent has none of its thread's), and `disallowedTools`, the board's tools that are the thread's own
  (`BUILDER_KEPT_FROM`: `quiz_ask`, `quiz_hint`, `quiz_mark`, `learning_finish`, `request_user_input`). It keeps
  `learning_get`, `learning_set` (it registers the objectives of the guide it writes), `quiz_prepare` and the docs
  server.
- **A prepared question's answer never goes through the thread.** What a subagent returns is its call's result, an
  item of the thread that every client is sent (the web draws it in the folded working and beside the subject), and
  its own messages are items under that call. So the builder doesn't return a question: it hands each one to the
  board with `quiz_prepare` (the fields of `quiz_ask`, kept in `learning_prepared` with the answer key) and returns the
  id the board gives, `P<n>`. The thread asks it with `quiz_ask`'s `prepared` and nothing else, and reads what was
  expected, to mark or to give a hint, from `learning_get`, where the open question is. `quiz_prepare`'s `expected` and
  `check` are kept out of the thread as `quiz_ask`'s are ("The answer key in the thread", below), and `learning_get`
  lists the prepared questions not asked yet without their keys. To have a mark decided, the thread gives the builder
  the question's id and the user's answer, and the builder reads the key itself. The builder is told never to write an
  unmarked question's answer in what it returns, in a message, or in a command: that, as for the thread's own
  messages, is the agent's to keep to.
- **The thread is told** (`learningThread`'s `builder`, from `PromptContext.builder`): "The prompt", above. The builder
  is told what it is, the pieces it's started for and what each returns, that it never talks with the user, and that
  it doesn't change the project.
- **Both read one fact**, at each launch: `TaskRepo.learningBuildModel(thread)` (`learning_subjects.build_model` by the
  subject's `task_id`). `Prompts` and `LaunchFacts` are above the learning area in the dependency order, so the read
  is in the task repository, which the learning tables already join. A change to `build_model` (`learning.update`)
  applies from the thread's next run; cleared, the thread builds for itself again.
- **Without one** (null, the default) nothing changes: the thread does everything, as before HE-134.
- **A subject of no project** (HE-135) has its builder the same way. Its builder is told, as its thread is, that there
  is no repository and that it works from sources it finds and reads (`learningBuilder`'s `inProject`, from the
  launch's `builder.inProject`), and the thread's paragraph says "the subject's sources" where it says "the code".
- **Claude Code only.** Codex and ACP agents aren't given the subagent, so a thread on one is told nothing of it and
  builds for itself, whatever `build_model` says; the web offers the second picker only for a thread on Claude Code.
- The builder's steps show in the thread as any subagent's (folded with the rest of the working), and beside the
  subject as the agent's subagents do (HE-130).

Checked on Claude Code 2.1.332: a `--agents` definition with a model's id runs its subagent on that model while the
session runs on another, and its `skills` are loaded from a folder given with `--add-dir`, as a run's skills are.

## Data

One migration, `2026-11-29-learning.ts`, HE-128's `2026-11-30-learning-summary.ts` (the subject's `summary`),
HE-135's `2026-12-01-learning-without-project.ts`, which makes `learning_subjects` again with `project_id` nullable
(SQLite can't drop a NOT NULL; its rows are kept, a test holds it: `platform/Migrations.test.ts`), and HE-134's
`2026-12-02-learning-build-model.ts` (the subject's `build_model`) and `2026-12-02-learning-prepared.ts`
(`learning_prepared`). HE-134's first runs `after` HE-135's: that one copies `learning_subjects` by a list of its
columns, and would leave a column added before it out. Every table is STRICT.

| Table                 | Columns                                                                                                                                                                           |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `learning_subjects`   | id, profile_id, project_id (both cascade; project_id null for a subject of no project, HE-135), name (unique per profile and project, NOCASE, and per profile among those of no project: two partial indexes, as a unique index takes every NULL for different), scope, guide (a Docs slug), task_id (its thread), commit_sha, status, known_at, summary (HE-128), build_model (HE-134), created_at, updated_at |
| `learning_objectives` | id, subject_id (cascades), number (`O<n>`, unique in the subject), text, core, refs (JSON), kinds (JSON), check_command, retired, created_at, updated_at                         |
| `learning_questions`  | id, subject_id (cascades), number (`Q<n>`), objectives (JSON ids), kind, final, prompt, options (JSON), starter, language, expected, check_command, commit_sha, request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at |
| `learning_prepared`   | HE-134. id, subject_id (cascades), number (`P<n>`, unique in the subject), objectives (JSON ids), kind, final, prompt, options (JSON), starter, language, expected, check_command, commit_sha, question_id (the question it was asked as; null until then), created_at |
| `tasks`               | `learning_subject_id`: the subject a learning thread is for                                                                                                                       |

Decided here, where the plan's table differed:

- **Levels aren't stored.** The plan had a `level` column; the board works levels out on every read with `decide`,
  so a level can never disagree with the questions, and changing the rule's numbers (which the trial is for)
  re-levels every subject at once. A subject's few dozen questions cost nothing to read.
- **The subject and its thread name each other**: `learning_subjects.task_id` (listing a subject with its thread) and
  `tasks.learning_subject_id` (so `threadKindOf`, a pure function of the row, knows the subject). Both are written
  once, in `learning.create`'s transaction, as a pen and its thread are.
- Objectives and questions are **numbered in their subject** (`O1`, `Q1`, as the skill names them), never reused.
  Objectives are kept in their numbers' order, so no `position`. An objective is retired, never deleted.
- A question keeps `request_id`, the board question in its thread that asked it (task 3), so the card and the record
  find each other.
- `commit` and `check` are SQL keywords: the columns are `commit_sha` and `check_command`, read as `commit` and `check`.

`LearningRepo` (`learning/LearningRepo.ts`) has: `subjects` (of a project, of a profile, or with `alone` only a
profile's of no project), `subject`, `byName` (in a project, or with none among the profile's of no project),
`ofThread`, `insertSubject`, `updateSubject`, `deleteSubject`, `objectives` and `questions` (of a list of subjects, a
question with its answer key), `insertObjective` and `insertQuestion` (each numbered after its subject's others: call
them in a transaction), `updateQuestion` (the answer, mark, feedback). HE-128 added `updateObjective`, `question` (one, with its answer key),
and `insertObjective` with the number it's given (`learning_set`'s `O5`, when it's free). HE-134 added `prepared` (a
subject's, asked ones too, each with its answer key), `insertPrepared` and `askedPrepared`.

## The rule

`learning/decide.ts`: `decide(objectives, questions, rule = RULE)`, a pure function with a test for every line
(`decide.test.ts`). The agent judges each answer (the mark); `decide` says what the marks add up to.

`RULE` is the rule's numbers, in one place here and in one table in the skill (`skills/learning-quiz/SKILL.md`, "The
rule for knowing a subject"): change both together.

| Name        | Value  | Read by                                                                  |
| ----------- | ------ | ------------------------------------------------------------------------ |
| `correct`   | 2      | `decide`: correct answers without a hint that make an objective solid    |
| `kinds`     | 2      | `decide`: of at least this many kinds                                    |
| `applied`   | true   | `decide`: one of them applied (Predict, Fix, Write), if the objective lists an applied kind |
| `apart`     | 1      | `decide`: at least this many other questions (of any objective) between any two of them |
| `rest`      | 3      | The agent (task 3 may say it in `learning_get`): an objective isn't chosen if asked in the last three |
| `placement` | 4 to 5 | The agent: questions in the first sitting's placement                    |
| `final`     | true   | `decide`: the subject is known only once the final task is passed too    |

- An objective is **new** with no marked answer (an open question, or one closed `unanswered`, isn't one), **shaky**
  once asked and not solid, **solid** when, since its last wrong answer, it has `correct` right answers without a hint
  of `kinds` kinds, each two `apart` apart, one applied when the objective lists an applied kind.
- A **wrong** answer ("I don't know" is marked wrong) starts it again: only the answers after it count. A **partly**
  right answer, a right one **with a hint** and an **unanswered** question move nothing.
- A question counts for **every objective it lists** (an applied answer counting for a simpler objective it depends on).
- A **retired** objective is levelled but left out of the counts and of what the subject needs.
- The subject is **known** when every core objective that isn't retired is solid (there is one at least) and a final
  task (`final`) was marked correct without a hint, asked once they all were solid. A final task passed before that
  doesn't count.
- For each objective not solid, `needs` is roughly what's left: at least `answers` more, of a kind other than
  `other_than` (while its answers are of too few kinds), and an applied one (`applied`). The level itself is exact.

## Wire shapes

In `packages/contracts/src/learning.ts`. Ids: `SubjectId`, `ObjectiveId`, `QuestionId`.

- `QuestionKind`: `pick`, `find`, `read`, `explain`, `predict`, `fix`, `write` (easiest first, the skill's order);
  `APPLIED_KINDS`, `isApplied`. `Level`: `new`, `shaky`, `solid`. `SubjectStatus`: `learning`, `paused`, `known`.
  `Mark`: `correct`, `partly`, `wrong`, `unanswered` (closed without an answer: the user stopped).
- `LearningSubject`: the row's fields (`task_id` null once its thread is gone; `summary`, the agent's at
  `learning_finish`; `build_model`, HE-134, optional: absent from older servers), with `levels` (`LevelCounts`:
  objectives not retired at each level) and `last_asked_at`, worked out.
- `LearningObjective`: `number`, `text`, `core`, `refs`, `kinds`, `check` ("Checked with"), `retired`, and the
  rule's `level`, `counting` (the question ids that count towards it) and `needs` (`ObjectiveNeeds`, null once solid).
- `QuizQuestion`: `number`, `objectives` (ids, the first the one it was chosen for), `kind`, `final`, `prompt`
  (Markdown), `options`, `starter` and `language`, `expected` and `check`, `commit`, `request_id`, `asked_at`, `answer`,
  `answered_at`, `mark`, `hinted`, `feedback`, `marked_at`.
- `LearningSubjectDetail` (`learning.subject`): `subject`, `objectives`, `questions` (in order), `known`, `final` (the
  final task's question id that passed).
- `NewSubject`: `project_id?`, `profile_id?`, `name`, `scope?`, `guide?`: a project, or (HE-135) with none the profile
  whose subject it is (`Invalid` with neither, or with a project of another profile); and HE-134's `model?` (its
  thread's) and `build_model?`. `SubjectPatch`: `name?`, `scope?`, `guide?`, `status?`, `commit?`, `build_model?` (null
  or blank: none).
- `LearningSubject.project_id` and the `learning` event's are null for a subject of no project.

**A question's `expected` and `check` are null in everything a client gets until it's marked** (`correct`, `partly`
or `wrong`; an `unanswered` one may be asked again, so it keeps them back too): `Learning.subject` sends questions
through `clientQuestion`. The repository reads them whole, for the agent's tools.

### The question card

A quiz question in its thread is a board question (a `question` request, as `request_user_input` opens, so the open,
answer and moved-on rules are the existing ones) whose `metadata.quiz` (`QUIZ_METADATA`) is a `QuizCard`:
`subject_id`, `question_id`, `number`, `kind`, `objectives` (as `O<n>`), `final`, `options`, `starter`, `language`. The
question's text is the request's one question. `quizCardOf(request)` reads it (null for any other request). It never
holds the answer key. `quiz_ask` opens it ("The board tools", below); the web draws it (`task/thread/QuizCard.tsx`,
"The web", below).

## The board tools

HE-128. On the board's own MCP server (`mcp/tools/learning.ts`); what each does is `learning/Quiz.ts`'s (`Quiz`, beside
`Learning` in `Main.ts`). All are thread tools (`THREAD_TOOLS`: an agent on another host is refused), allowed in plan
mode, not for reviewers, and refused with `Unavailable`'s reason while the experiment is off. Ids are as the skill
says them: objectives `O<n>`, questions `Q<n>` (`o3` and `3` are taken too).

| Tool              | Offered to       | Takes                                                                                                                             | Does |
| ----------------- | ---------------- | --------------------------------------------------------------------------------------------------------------------------------- | ---- |
| `learning_get`    | Learning threads | nothing                                                                                                                           | The subject (name, scope, `project`: whether it's a part of one (HE-135), guide, commit, status, summary); its objectives with `level` and `needs`; the last 10 questions with their answer keys (the agent's own); `asked`; `open` (`Q<n>` or null); `prepared` (HE-134: the last 10 prepared questions not asked yet, each `P<n>` with its objectives, kind, `final` and its prompt's first line, without its answer key); `rule` (`levels`, `known`, `final_passed`, `resting`: the objectives of the last `rest` questions, `placement`, the rule's numbers); `wants`, a sentence of what the rule still wants |
| `learning_set`    | Every thread     | `subject?` (a name), `guide?`, `commit?`, `objectives?`: each `{ id?, text?, core?, refs?, kinds?, check?, retired? }`            | An objective with an id that was there before the call is changed (only what's given); one with a free id is added with it, then those without one after every id taken, so one never takes an id another of the call names (`text` needed; core by default). Never deleted: retired. Answers with `added`, `updated` and the objectives with their levels |
| `quiz_ask`        | Learning threads | `objectives?` (`O<n>`, the one it was chosen for first), `kind`, `prompt`, `options?` (Pick: 2 to 7), `starter?`, `language?`, `expected`, `check?`, `final?`, `commit?`; or (HE-134) `prepared` (`P<n>`) alone | Records the question and opens its card. The run's `attention` is `Q<n> · <kind>: <first line>`, so it ends in Needs attention, as after `request_user_input`. A final task's objectives are all the core ones by default. With `prepared`, the question is the one handed over with `quiz_prepare`, as it was prepared |
| `quiz_prepare`    | Learning threads | A question whole, as `quiz_ask` takes one: `kind`, `prompt` and `expected` needed | HE-134, for the thread's builder: keeps the question with its answer key (`learning_prepared`), checked as `quiz_ask` checks one, and answers with its id, `P<n>` (numbered in the subject, never used again). Nothing is shown to the user, and the run's `attention` isn't set |
| `quiz_hint`       | Learning threads | `hint`                                                                                                                            | For the open question the user asked a hint for (not answered yet): closes its card if it's still open, opens it again with the hint (`QuizCard.hint`, and below the prompt in the question's text), records `hinted` and the new `request_id`, and sets the run's `attention` as `quiz_ask` does |
| `quiz_mark`       | Learning threads | `question?` (the open one by default), `mark`, `feedback?`, `hinted?`, `answer?`, `contested?`, `expected?`                       | Records the mark and the feedback (hinted if the card's hint was asked, or `hinted`); `answer` for one given in a message. Closes the card if it's still open. Answers with `moved` (each objective's level before and after), the levels and `wants` |
| `learning_finish` | Learning threads | `summary?`, `paused?`                                                                                                             | Known: refused with `wants` until `decide` says known; then status `known`, `known_at` and `summary`. Paused: open questions marked `unanswered` and their cards closed, status `paused`, its summary kept |

- **Offered only to learning threads** (`LearningOnly`): a run's tool list comes from its audience (`ToolAudience` in
  `packages/shared`: `review`, `learning`, or `thread` for any other), which the launch records in `mcp-run.json`
  (`review`, and `learning: true` for a learning thread's run) and makes the in-process manifest for. Before HE-128
  this was a `review` flag. A tool not offered can still be called by name, so the handlers refuse any task but a
  learning thread (`NOT_A_LEARNING_THREAD`), and act on that thread's subject only.
- **`learning_set` from another task** names the subject (in any case) among its own project's; a task in another
  project doesn't reach it. HE-135: a task in no project names one among its profile's subjects of no project. A subject that isn't there is refused, with the project's subjects named:
  subjects are made on the Learn page, and a guide whose subject doesn't exist yet leaves its objectives on its
  `objectives` page, which the subject's thread registers at its first sitting (the skill says so).
- **What `quiz_ask` refuses**: while a question is open (mark it first, `unanswered` if the user moved on); objectives
  unknown or retired, or none (but for a final task); a blank prompt or `expected`; a Pick question with fewer than two
  options, more than 7, blank or repeated ones, or one called `Hint` or `I don't know`; options on any other kind.
- **What `quiz_ask` refuses of a prepared question** (HE-134): one the subject hasn't (it names those not asked
  yet); one asked already (once only: it says as which `Q<n>`); anything else given with `prepared`; one whose
  objectives were retired since, or are all gone. `quiz_prepare` refuses what `quiz_ask` refuses of a question given
  whole.
- **What `quiz_mark` refuses**: no open question; one that isn't open (marked already) unless `contested`, which marks
  it again (and `expected`, only then, corrects the answer key); a question the subject hasn't.
- Not rerunnable but `learning_get`: a call cut short by a restart is answered that it was interrupted.

### Answering the card

The card's question has the prompt as its text and, as options, a Pick question's own followed by `QUIZ_HINT` ("Hint")
and `QUIZ_DONT_KNOW` ("I don't know") (`packages/contracts`): one choice, or an answer of one's own (text, or code). It
is answered with `threads.answerQuestion`, as any board question is (`Questions.answer`: the open, answered and
moved-on rules are the existing ones). The learning area registers its answerer (`Questions.onQuizAnswer`, as the merge
area registers the merge approval's): it says what the agent is sent (`learning/text.ts` `answeredText`), and records
once that is sent, after the thread's other questions are settled.

| On the card  | The agent is sent                                             | Recorded                                                                                     |
| ------------ | ------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| An option    | `Q3, my answer: B`                                            | `answer`, `answered_at`                                                                      |
| Text or code | `Q3, my answer: …` (several lines: on the lines after)        | `answer`, `answered_at`                                                                      |
| I don't know | `Q3: I don't know.`                                           | `answer` "I don't know" (the agent marks it wrong)                                           |
| Hint         | `Q3: a hint, please.`                                         | `hinted`. The agent gives the hint with `quiz_hint`, which opens the card again              |

A reply typed in the thread instead settles the card as replied, as for any question: the agent gives what it said in
`quiz_mark`'s `answer`.

The card opened again is the agent's to open, in the turn that reads the hint's message, not the board's as it sends
it: a message to a run that is live is steered (or queued), and its `user_message` item is written only when the agent
takes it in, so a card the board opened at once would come before it, and the moved-on rule would refuse its answer.
The turn that gives the hint then ends waiting on the card, as one that asks does (`quiz_hint` sets its attention).

### The answer key in the thread

A client is sent a thread's items (`threads.watch`, `threads.page`), and those keep the agent's tool calls. So the
thread keeps the learning tools' calls without their answer keys, whichever agent made them (`Threads`' `keyless`,
on every write: Claude's, Codex's and ACP's calls all name the tool and the `huntaway` server the same way):
`quiz_ask`'s and (HE-134) `quiz_prepare`'s `expected` and `check` and `quiz_mark`'s `expected` are left out of their
input, a subagent's calls as the thread's own, and `learning_get`'s
result has its questions' `expected` and `check` null (`holdsAnswerKey`, `keylessInput`, `keylessResult` in
`packages/contracts`; a result that can't be read, cut short, is replaced by a line saying so). The agent's own
conversation has them; the record in `learning_questions` is the one copy the board keeps.

### The fake agent

`packages/testing/bin/fake-quiz.ts`, which fake-claude runs for a prompt containing `fake-quiz` (a subject whose scope
says it: the start message quotes it) or an answer from a card. It registers O1 (Pick, Predict) and O2 (Read, Write) if
the subject has none, marks the open question (wrong for "I don't know" or `fake-wrong`, else correct), gives a hint
with `quiz_hint` when asked, pauses on `fake-quiz-stop`, finishes when the rule says known, asks the final task once both are solid, and
otherwise asks about the first objective not solid that the last question wasn't on, of the kind its `needs` want: a
subject is known after five answers. To try it: a test server with the fake claude, the experiment on, and a subject
whose scope is `fake-quiz`.

## The web

HE-130. All of it shows only while the experiment is on (`experimentsAtom` has `learning`); the host refuses the RPCs
anyway while it's off.

**Only the hosts that have Learning are asked** (HE-133). `experimentsAtom` is the page's own host's switch, and a board
has other hosts: one that doesn't sync its settings may have Learning off (its `learning.*` calls are `Unavailable`),
and one on a build older than Learning hasn't the calls at all (Effect's RPC server answers "Unknown request tag:
learning.subjects"). `hostHasExperiment(board, host, "learning")` (`packages/client`, `board/board.ts`) reads the host's
own `HostSettings.experiments` as its board has them, which an older build never lists `learning` in. So:

- the profile's Learn page reads `learning.subjects` only from the hosts that have it, as one list (`Subjects`, one atom
  over a query for each host): what has come while the rest is read, a host's failure under its name, and "No subjects
  yet" once, when every host answered with none. Under it, a line names the hosts left out and why ("Not shown:
  <profile>'s subjects on <host>, which hasn't Learning…");
- New subject from the profile's page offers only the projects on hosts that have it, and (HE-135) "No project" only
  on those hosts;
- a project's Learn page on a host without it says so in place of its subjects, with no New subject, and the sidebar
  shows no Learn button beside such a project.

### Pages and routes

| Route                              | Page                                                                                                     |
| ---------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `/p/<project>/learn`               | The project's Learn page (`learning/LearnPage.tsx` `ProjectLearnPage`): its subjects, New subject         |
| `/profile/<name>/learn`            | The profile's (`ProfileLearnPage`): every subject of its projects, on each host it's on, each with its project, and (HE-135) its subjects of no project ("No project") |
| `/p/<project>/learn/<subject>`     | The subject's page (`learning/SubjectPage.tsx`)                                                           |
| `/profile/<name>/learn/<subject>`  | HE-135: the page of a subject of no project (the same component). Its host is the one its thread is on, else the first its profile is on that has Learning |

`router.ts` has them as `learn` (`projectId`, `subject?`) and `profileLearn` (`profile`, `subject?`). A learning thread's
own link (`/t/<id>`) moves on to its subject's page (`App.tsx`, as other threads move on to their boards), its
project's or its profile's. The sidebar links
them: a project's row has a Learn button beside it (`ProjectRow`, shown on hover, while its Learn page is open, and
always in the narrow layout), and the profile's pages have **Learn** (`PluginEntries.tsx` `LearnEntry`).

- **A subject's row** (`SubjectRow`): its name, status, whether its thread is running or asks ("A question is
  waiting", its thread in Needs attention), its scope, a bar of its levels (`LevelBar`) and "3 solid · 1 shaky · 2
  new" (`learning.ts` `levelsText`), "Last sat" (`last_asked_at`), its guide (the docs plugin's page,
  `/docs/<profile id>/d/<slug>`), and Continue (Open once known).
- **New subject** (`NewSubject.tsx`): the name, what it should cover and what for (the scope), and the guide: _Write
  one first_ (none) or _Use an existing guide_, a link to a Docs document or its slug (`guideSlug` takes the slug out
  of a link to any of its pages). From the profile's page it asks for the project too, **No project** first (HE-135;
  on each host the profile is on, named when there are several), then the profile's projects; the name's and the
  scope's examples follow the choice. `learning.create`, then the subject's page. `Conflict` is said as "<project> has
  a subject called that already", or "You have a subject called that already". HE-134: and two models
  (`Models.tsx`), **Thread's model** (the models of the config the thread will run on, the first its project offers,
  or its profile for a subject of no project; none picked is what it inherits) and **Guide and questions**
  (`BuildModelPicker`: Claude's, or _Same as the thread_), the second only where that config is Claude Code's
  (`hasBuilder`).
- **The subject's page** is the thread's own view (`TaskView`) with an `aside`: the subject's column
  (`SubjectAside`) in place of the key items beside the thread, under the agent's todo list and subagents as the key
  items have them (the header leaves its Agents pill to the column), and where the view isn't wide enough for a column, a
  tab of its own, **Objectives**. The column has the subject (status, levels, last sat, guide, its scope folded, and
  its summary once it has one), its objectives (each with its level; opened, its refs, what it still needs
  (`needsText`) and its questions, those counting towards it marked), the final task's questions, the retired
  objectives folded, and **Remove subject**, which asks first (`learning.remove`, then the Learn page). A subject
  whose thread was deleted shows the column alone. HE-134: under the levels, **Guide and questions** with the
  builder's model (`BuildModel`: `learning.update`'s `build_model`, saved as it's picked), for a thread on Claude
  Code; the thread's own model is beside its message box, as any thread's.
- **The thread in the task view** (`isLearningThread`): its tabs are Thread, Terminal and Details (no Changes, Code or
  Review); it opens on Thread in any status (`openingTab`); no Start button (its start message is sent when it's made);
  its breadcrumb and Back go to the project's Learn page. It's _lasting_ (`taskFacts`): no status list, merge, pull
  request or worktree in Details, which says what a learning thread is. One in no project (HE-135) goes back to its
  profile's Learn page (its breadcrumb is "<profile> · Learn"), and isn't on the profile's board with the scratch tasks
  (`useBoardTasks`).

The queries are `learning.subjects` and `learning.subject`, read again on the host board's `learning` counters
(`invalidate.ts` `triggers`: by project or profile, and by subject), so a level that moves as a question is marked
shows at once on the page and the card.

### The question card

`task/thread/QuizCard.tsx`. `itemModel.ts` makes a `quiz` row of a board question whose metadata is a `QuizCard`
(`quizCardOf`): its prompt (the request's question, without the `**Hint:**` the server adds under it for where the
card isn't drawn), and its state from the request's resolution, as the learning area closes cards: `answered` (the
choices and text given), `hinted` ("A hint was given…"), `unanswered` ("Not answered"), `replaced`, `expired`, or
`replied` (a reply in the thread, or marked from one).

- **Its head**: `Q3 · Predict · O1, O2` (or **Final task**), and how it stands: the mark (`MarkPill`: correct, with a
  hint, partly right, wrong), waiting for the mark, hint asked for, hint given below, answered in the thread, or not
  answered (one the conversation moved past, `lastSent`, as for any board question).
- **The prompt** as Markdown with its code blocks highlighted (`Markdown code`: `MarkdownView`'s `pre` drawn by
  `HighlightedCode.tsx`, Shiki in the Changes tab's worker, `highlight.ts` `fenceLang` and `useCodeHighlight`), then
  the hint, when the card was opened again with one.
- **Open**, by kind: Pick's options as chips (radios: pick one, then Answer); a monospace box with the starter code in
  it for Write and Fix, or any question with starter code (`isCodeQuestion`), where Tab indents and Shift+Tab takes an
  indent off (`indented`); else a text box. **Answer** (Ctrl+Enter), **Hint** and **I don't know** are
  `threads.answerQuestion` with the option, the text, `QUIZ_HINT` or `QUIZ_DONT_KNOW`. Answer is off until there's
  an answer (for code, something other than the starter as it was). What's typed or picked is a draft kept by the question
  (`state/drafts.ts` `quizDraftAtom`, `ia.quiz.draft.<question id>`), so the card opened again with a hint, and a card
  drawn again (the thread shown again after the Objectives tab, the page loaded again), start from it; an answer or I
  don't know ends it.
- **Settled**: the answer given (code highlighted in the question's language), and once the record has a mark
  (`learning.subject`, read only for a card that isn't open), the feedback and, folded, the answer the agent expected.
  A card closed by asking for a hint shows neither: the card opened again under it has the question's mark.

### Folded working

`turnFold.ts` `finishedTurns(items, learning)`: in a learning thread (`ItemList`'s `learning`, from `Thread`) every
turn folds whatever _Fold finished turns_ says, its reasoning too, and so does the turn still going, from its first
step on ("Working · 3 steps", `result` null). Text, cards and questions stay out. A folded row opens as any does.

### The phone

No card yet (phase 3). The phone app draws a quiz question as a board question: its text, Hint and I don't know as
choices, and a box for a typed answer, which answer it as the web's card does. Its thread shows the agent's steps
folded already. Its Tasks tab lists projects' tasks, so the thread of a subject of no project (HE-135) isn't listed
there: the phone's Learn screen (phase 3) is where it will be.

## RPCs and the event

`LearningRpcs` (`packages/contracts/src/rpc/learning.ts`), in `HostRpcs`, served by `rpc/learning.ts` on the board and
on the read-only server (where the experiment is off, so its reads are `Unavailable`):

| RPC                 | Payload                         | Gives                   | Errors                                   |
| ------------------- | ------------------------------- | ----------------------- | ---------------------------------------- |
| `learning.subjects` | `project_id` or `profile_id`    | `LearningSubject[]`     | NotFound, Invalid (neither or both), Unavailable |
| `learning.subject`  | `id`                            | `LearningSubjectDetail` | NotFound, Unavailable                    |
| `learning.create`   | `subject: NewSubject`           | `LearningSubject`       | NotFound, Invalid, Conflict (`duplicate_name`), Unavailable |
| `learning.update`   | `id`, `patch: SubjectPatch`     | `LearningSubject`       | NotFound, Invalid, Conflict, Unavailable |
| `learning.remove`   | `id`                            | nothing                 | NotFound, Unavailable                    |

`subjects` and `subject` need `read`; the rest `operate`. Subjects are listed oldest first. A profile's are those of
its projects and (HE-135) those of no project; `learning.create` gives `NotFound` for a profile that isn't there.

The board event `learning` (`LearningChanged`: `profile_id`, `project_id` (null for a subject of no project),
`subject_id`, `removed`) is emitted after
each change commits: made, changed, removed, and (HE-128) a question asked, answered or marked, which changes levels. It carries
what to read again, not the subject. `packages/client`'s host board keeps, by subject, project and profile, the number of
the latest one about it (`learning`), which the web's queries read again on (`invalidate.ts`, HE-130).

## The server

`apps/server/src/learning/`, after `assistant` and before `mcp` in the dependency order
([06-server.md](06-server.md#dependency-order)): it uses the runs area (to start and delete its threads), and task 3's
board tools use it.

- `Learning.ts`: the service. `subjects`, `subject`, `create`, `update`, `remove`, and `ofThread` (the subject whose
  thread a task is: task 3's tools act on their thread's subject). Each refuses while the experiment is off.
  `SubjectNotFound` is its own error; the handler maps it, `ProjectNotFound` and `ProfileNotFound` to `NotFound`.
- `LearningRepo.ts`: the repository (above).
- `decide.ts`: the rule.
- `text.ts`: the thread's start message.

## Tests

- `learning/decide.test.ts`: every line of the rule, and changing its numbers.
- `learning/Learning.test.ts` (the whole board's services, `TestBoard`): refused while off; a subject made with its
  thread, off the board, started on the subject, lasting; made on a host without agents; levels from the questions and
  the answer key kept back until marked; known refused until the rule says so; renamed with its thread, with the
  events; two subjects of one project that don't touch each other, one removed with its thread and rows and the other
  whole. HE-135: a subject of no project made with its thread in none, keyed `S-1` and found by it, told it has no
  repository, listed for its profile and not its project, its name its profile's alone, what `create` refuses. HE-134: a subject's two models, its thread launched (`LaunchFacts.claude`) on its own with the
  builder on the other and told of it, the builder changed and cleared.
- HE-134: `agents/claude/launch.test.ts` (the `--agents` definition: its model, skills and the tools it's kept from;
  none without a builder), `agents/prompts/system.test.ts` (the thread's paragraph, none for Codex or an ACP agent;
  the builder's own prompt), `mcp/tools/learning.test.ts` (`quiz_prepare`: a question kept with its key and asked by
  its id as it was prepared, listed without its key, asked once, what it and `quiz_ask`'s `prepared` refuse; and the
  thread of a subject with a builder as a client reads it, the builder's call, its `quiz_prepare` under it and what it
  returned, with no answer key), `rpc/learning.test.ts` (`build_model` over the wire), and the browser's
  `learning.test.mjs` (both pickers in New subject, the fake agent launched with `--model` and `--agents`, the
  column's picker changed and cleared).
- `rpc/learning.test.ts`: the RPCs in process: refused while off, the errors as the contract's, `expected` and `check`
  null over the wire until marked; (HE-135) one of no project made, listed and refused by name over the wire.
- `packages/contracts/test/threadKind.test.ts`: the kind's rows.
- `agents/prompts/system.test.ts` (HE-129): the prompt's goldens, and each learning tool named as built.
- `agents/BuiltinSkills.test.ts` (HE-129): the checkout's skills pass the board's own validation (`discover`,
  `checkSkill`), read whole from the checkout or a release's folder, none from a folder that isn't there.
- `agents/AgentTools.test.ts` (HE-129): a learning thread's run gets both skills with every switch off, in a folder of
  its own, whole, gone with the thread; an ordinary task only when switched on (and not when its project switches it
  off); listed as built in and refused changes; a user's own and a project's own of the name take their place.

- `mcp/tools/learning.test.ts` (HE-128, through `ToolCalls` on `TestMcp`): refused while off and outside a learning
  thread; `learning_set` from the thread and from another task of the project by name, ids kept, retiring, what it
  refuses, another project's task not reaching it; `quiz_ask`'s record and card (no answer key on it or in what a
  client gets), the run's attention, the hint steered into a live run and taken in before `quiz_hint` opens the card
  again, which is then answered; `learning_set`'s numbering with ids and without mixed; the thread's tool calls
  without their answer keys (for any agent, as a client reads them); the answers as the agent is sent them and
  as recorded; what `quiz_ask` refuses; `quiz_mark` only on an open question unless contested; `learning_finish`
  refused until the rule is met, paused closing the open question, then known with its summary.
- `mcp/tools/tasks.test.ts`: the tool lists of each audience.
- HE-135: `platform/Migrations.test.ts` (the table made again with its rows, a null project, the two name indexes,
  the cascades); `agents/AgentTools.test.ts` (a learning thread in no project: both skills in its profile's
  `agent-threads`, what the profile switches on, never Google, gone with the thread; a scratch task in no project
  still none); `mcp/tools/learning.test.ts` (its thread's tools, `subject.project`, `learning_set` by name from a
  task in no project and from nowhere else); `agents/prompts/system.test.ts` (its prompt); `threadKind.test.ts`; a
  second whole-server test (its thread run by the fake claude in no project, a card answered and marked); and in
  `apps/web/tests/ui/learning.test.mjs`, one made from the profile's Learn page with No project offered first, its
  page, the list, a second of its name refused, off the profile's board, its thread's link, removed.
- `tests/e2e/learning.test.ts`: a whole server with the fake claude, two subjects in one project: one from
  `learning.create` to known, each question answered on its card with `threads.answerQuestion`, with no answer key in
  its thread while a question is open; the other given a hint (its card opened again by its agent) and then answered
  "I don't know", and left as it was.

- HE-130, the web: `apps/web/tests/ui/learning.test.mjs` (nothing while the experiment is off; a subject made from the
  Learn page with the fake claude, its first card a text box, a Write card's monospace box with the starter and Tab, a
  hint opening the card again, I don't know marked wrong, Pick's chips, on to known; the working folded; an objective's
  questions; the Learn page and the profile's; a second subject left as it was, then removed after asking; a thread's
  link opening its subject's page; a card's prompt with its code highlighted, its hint apart, a Fix card's starter, and cards closed without an answer). Unit: `tests/unit/turnFold.test.ts` (a learning thread's fold),
  `itemModel.test.ts` (the quiz row's prompt, hint and states), `openingTab.test.ts`.
- HE-133, several hosts: `apps/web/tests/ui/learningHosts.test.mjs` (a hub with Learning and a linked host without it,
  the same profile on both: one "No subjects yet", the host named as left out, no error, no Learn button beside its
  project, its project's Learn page saying why; then, with Learning on there too, its subject in the one list).
