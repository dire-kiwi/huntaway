# 16. Learning

HE-125, 29 November 2026. An agent teaches the user one subject of a project, then questions them on it until the
board's rule says they know it. The plan was approved as a Docs document (`he-125-learning-guides-and-quizzes`,
version 3); this page is the area as built, and each task of the stack adds what it built:

| #   | Task   | What                                                                                                    |
| --- | ------ | ------------------------------------------------------------------------------------------------------- |
| 1   | HE-126 | The `learning-guide` and `learning-quiz` skills (`skills/`), and [the guide page](../guide/learning.md)  |
| 2   | HE-127 | This page's foundation: the contracts, the tables, `learning/` on the server, the rule, `learning.create` |
| 3   |        | The board tools (`learning_get`, `learning_set`, `quiz_ask`, `quiz_mark`, `learning_finish`), the card  |
| 4   |        | The thread's real prompt (`prompts/learning.ts`), the two skills built in and given to every learning thread |
| 5   |        | The web: a Learn page per project and per profile, New subject, a subject's page, the question card      |

Everything is behind the `learning` experiment (Settings → Experiments) until the trial on Roadbook is done: every
`learning.*` RPC (and every method of `Learning`) is `Unavailable` (`what: "learning"`) while it is off.

## Subjects

**A project has as many subjects as the user likes, and each is learnt on its own**: its own thread, objectives and
record. Two subjects of a project can be under way at once, and removing one leaves the others whole (a test holds
this: `learning/Learning.test.ts`). A subject belongs to one profile's project; its name is unique among that profile's
subjects of the project, in any case.

A subject's status is `learning`, `paused` or `known`. `known` is the rule's to give: `learning.update` (and task 3's
`learning_finish`) refuses it with `Invalid` until `decide` says the subject is known, and sets `known_at`. A subject
that was known and then had a core objective go back to shaky keeps its status; its levels and `known` in
`learning.subject` say how it stands now (task 3 decides whether `quiz_mark` moves it back to `learning`).

## The thread

A subject's thread is a task row: `task_type` `learning`, in the subject's project (numbered and keyed as its tasks
are: `RB-12`), with `learning_subject_id` naming its subject, `use_worktree` false, titled with the subject's name
(pinned; renamed with it) and its scope as the description. `threadKindOf` gives
`{ _tag: "Learning", project_id, subject }`; a `learning` row without a project or a subject (none is made so) is taken
as a scratch task. Its row in each table over the kind:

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
| Its system prompt                    | `prompts/learning.ts` (`learningThread`): minimal until task 4 writes the real one            |

It reads the project's repository without changing it, as a scratch task in a project does: the prompt says so, and
the `learning-quiz` skill makes copies in the thread's folder for anything that writes. No worktree, so a subject
starts in seconds.

`learning.create` makes the subject and its thread in one transaction (a `task` and a `learning` event), then sends the
thread its start message as the user's (`learning/text.ts` `startMessage`: the subject, its scope, its guide or "write
one first"). A thread that can't start (a host run with `--no-agents`) waits in To do; the subject is made all the
same. `/new` in the thread starts a fresh conversation on the same subject: the record is in the tables.

`learning.remove` deletes the thread first (`TaskDeletion`: its agent stopped, its folder and rows gone), then the
subject with its objectives and questions. A thread deleted some other way (`tasks.delete`) leaves its subject with
`task_id` null.

## Data

One migration, `2026-11-29-learning.ts`. Every table is STRICT.

| Table                 | Columns                                                                                                                                                                           |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `learning_subjects`   | id, profile_id, project_id (both cascade), name (unique per profile and project, NOCASE), scope, guide (a Docs slug), task_id (its thread), commit_sha, status, known_at, created_at, updated_at |
| `learning_objectives` | id, subject_id (cascades), number (`O<n>`, unique in the subject), text, core, refs (JSON), kinds (JSON), check_command, retired, created_at, updated_at                         |
| `learning_questions`  | id, subject_id (cascades), number (`Q<n>`), objectives (JSON ids), kind, final, prompt, options (JSON), starter, language, expected, check_command, commit_sha, request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at |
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

`LearningRepo` (`learning/LearningRepo.ts`) has: `subjects` (of a project or a profile), `subject`, `byName`,
`ofThread`, `insertSubject`, `updateSubject`, `deleteSubject`, `objectives` and `questions` (of a list of subjects, a
question with its answer key), `insertObjective` and `insertQuestion` (each numbered after its subject's others: call
them in a transaction), `updateQuestion` (the answer, mark, feedback). Task 3 adds what its tools need beside these.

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
- `LearningSubject`: the row's fields (`task_id` null once its thread is gone), with `levels` (`LevelCounts`:
  objectives not retired at each level) and `last_asked_at`, worked out.
- `LearningObjective`: `number`, `text`, `core`, `refs`, `kinds`, `check` ("Checked with"), `retired`, and the
  rule's `level`, `counting` (the question ids that count towards it) and `needs` (`ObjectiveNeeds`, null once solid).
- `QuizQuestion`: `number`, `objectives` (ids, the first the one it was chosen for), `kind`, `final`, `prompt`
  (Markdown), `options`, `starter` and `language`, `expected` and `check`, `commit`, `request_id`, `asked_at`, `answer`,
  `answered_at`, `mark`, `hinted`, `feedback`, `marked_at`.
- `LearningSubjectDetail` (`learning.subject`): `subject`, `objectives`, `questions` (in order), `known`, `final` (the
  final task's question id that passed).
- `NewSubject`: `project_id`, `name`, `scope?`, `guide?`. `SubjectPatch`: `name?`, `scope?`, `guide?`, `status?`,
  `commit?`.

**A question's `expected` and `check` are null in everything a client gets until it's marked** (`correct`, `partly`
or `wrong`; an `unanswered` one may be asked again, so it keeps them back too): `Learning.subject` sends questions
through `clientQuestion`. The repository reads them whole, for the agent's tools.

### The question card

A quiz question in its thread is a board question (a `question` request, as `request_user_input` opens, so the open,
answer and moved-on rules are the existing ones) whose `metadata.quiz` (`QUIZ_METADATA`) is a `QuizCard`:
`subject_id`, `question_id`, `number`, `kind`, `objectives` (as `O<n>`), `final`, `options`, `starter`, `language`. The
question's text is the request's one question. `quizCardOf(request)` reads it (null for any other request). It never
holds the answer key. Task 3 opens it from `quiz_ask`; task 5 draws it (`task/thread/QuizCard.tsx`).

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

`subjects` and `subject` need `read`; the rest `operate`. Subjects are listed oldest first.

The board event `learning` (`LearningChanged`: `profile_id`, `project_id`, `subject_id`, `removed`) is emitted after
each change commits: made, changed, removed, and (task 3) a question asked or marked, which changes levels. It carries
what to read again, not the subject. `packages/client`'s host board keeps, by subject, project and profile, the number of
the latest one about it (`learning`), for task 5's queries to read again on.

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
  whole.
- `rpc/learning.test.ts`: the RPCs in process: refused while off, the errors as the contract's, `expected` and `check`
  null over the wire until marked.
- `packages/contracts/test/threadKind.test.ts`: the kind's rows.

Task 3 adds the tools against the fake agent and the whole-server test from `learning.create` to `known`; task 5 the
browser checks.
