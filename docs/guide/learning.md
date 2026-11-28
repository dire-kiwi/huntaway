# Learning a project

Agents write most of the code in a project, and reading their summaries tells you what changed, not whether you
understand it. Learning is two skills that fix that, one subject at a time:

- **`learning-guide`** has an agent write you a guide to one subject of a project: what it does, how it works, real
  code, a walkthrough, exercises, and a list of **objectives** (things you can do when you know it). The guide is a
  Docs document, labelled `learning`.
- **`learning-quiz`** has an agent question you on that subject, one question at a time, until you know it. It makes
  each question from the repository as it is, writes the answer down before it asks, and runs the code you write. It
  keeps a **record**, so you can stop and carry on another day.

A **subject** is sized to be learnt in a few sittings: "Roadbook: the language", "Roadbook: how a chart runs", not
"Roadbook". A project can have as many subjects as you like, each learnt on its own. Both skills work for Claude Code
and Codex agents. They are in this repository, in [`skills/`](../../skills/).

## The skills on the board

The board ships both skills: they are **built in** (HE-129), packaged with the server, so there is nothing to add.
Settings → Skills and MCP lists them under _Built into the board_. They can't be edited there.

- **A subject's learning thread** has both, whatever is switched on.
- **Other tasks** have them only where they're switched on, as any global skill: the profile's chip under each one in
  Settings → Skills and MCP turns it on for the profile's projects, and a project can override that in its own
  settings (_Profile default_, _On_ or _Off_). They are off until you switch them on. To write a guide or be quizzed in
  a scratch task (below), switch them on for its profile.
- **A skill of yours with the same name** takes the place of a built-in one: add a global skill (or a skill source)
  named `learning-quiz` to try a changed version, or a project's own skill of that name for one project.

A board from before HE-129 doesn't have them built in. There, add them from git: Settings → Skills and MCP → Add from
git, the repository `dire-kiwi/huntaway` (or a local path to a checkout of it on the host), branch `main`, **Subfolder**
`skills`, then switch them on for the profile with the source's chip. On a board with built-in skills, that source
isn't needed any more: remove it, or keep it to try the repository's newer versions first (its skills take the
built-in ones' place).

Both skills use the `docs` server (they publish and read Docs documents), so the profile needs it on too.

Two experiments make the quiz better (Settings → Experiments):

- **Fold finished turns**: keeps the agent's steps closed once a turn has finished. Its steps include writing down
  the answer before it asks you, so without this you can see the answer by opening them.
- **Interactive replies (A2UI)**: questions with options come as a choice you click, instead of letters you type.

## Writing a guide

1. **Make a scratch task in the project**: _New task_, pick **Scratch**, and pick the project (or type `in:` and its
   key). Its agent works in a folder of its own and reads the repository without changing it.
2. **Ask for the guide**: `/learning-guide Roadbook: the language`, with anything that helps ("I want to review what
   agents write in it"). On Codex, ask for the skill by name: "use the learning-guide skill on …".
3. **Answer its one question**: what the guide is for, what you know already, and how deep. Each has a default, so
   "defaults" is an answer.
4. **Correct its proposal.** It reads the code, the project's documentation, its tests and the board's tasks that built
   the subject, then shows you an outline and five to nine objectives. Change them now: what to leave out, what is
   missing, which objectives matter most. A subject that needs more than nine objectives is split, and it says how.
5. **Read the guide.** It publishes it in Docs, in the project's folder, and gives you the link. The guide names the
   commit it was written against. Select text and comment on it in Docs for anything wrong or unclear: the agent
   publishes a new version of the same document.

The guide's pages: `index` (the subject in a paragraph, a diagram of its parts, the objectives), one page for each
idea (why it exists, how it works, real code, a worked example, what trips people up, questions to check yourself),
`walkthrough` (one thing followed end to end), `exercises` (each with the command that says whether it worked) and
`objectives` (the list the quiz works from, and the final task).

## Being quizzed

1. **Start it** in the same scratch task, or in a new scratch task of the project:
   `/learning-quiz Roadbook: the language`. It finds the guide, reads its `objectives` page and the record so far, and
   says where you are. With no guide, it works out objectives from the code and shows them to you first.
2. **Placement** (the first sitting only): four or five quick questions, to find what you know already.
3. **The questions.** One at a time, on the objective you are weakest on, each a step harder than the last you got
   right. The kinds: **Pick** (choose an option), **Find** (where something is, or where a change goes), **Read** (what
   some code does), **Explain** (why it is so), **Predict** (what happens for given inputs), **Fix** (what is wrong with
   broken code, and the correction) and **Write** (code that does what is asked). Predict, Fix and Write are the
   **applied** kinds: the agent checks them by running something.
4. **Answer** in the message field. Code goes in a fenced block (` ``` `), or in a file in the task's folder if the
   question names one. After each answer you get the mark (right, partly or wrong), what was missing, and where it is
   in the code and in the guide.

What you can say instead of an answer:

| You say                            | It                                                                                                  |
| ---------------------------------- | --------------------------------------------------------------------------------------------------- |
| **stop**                           | Saves the record and says where you are. Carry on another day with `/learning-quiz` and the subject |
| **hint**                           | Gives one hint. The answer then counts as hinted, which doesn't make an objective solid             |
| **I don't know**                   | Counts as wrong, and explains the answer. The question comes back later in another form             |
| "I think that was right, because…" | Reads the code again, and changes the mark or shows you the line that decides it                    |

## When you know it

Each objective is **new** (not asked yet), **shaky** (asked, not solid) or **solid**: two right answers without a
hint, of two different kinds, not one straight after the other, and one of them applied if the objective can be. A
wrong answer makes a solid objective shaky again. When every core objective is solid, the agent gives one larger
**final task** across them; when that passes, you know the subject, and it sums up what you know and what to learn
next.

The agent marks each answer, and the rule makes its decisions visible: it says after each answer what an objective
still needs. The rule's numbers are in one table in the `learning-quiz` skill
([`skills/learning-quiz/SKILL.md`](../../skills/learning-quiz/SKILL.md), "The rule for knowing a subject"), to be
tuned as it is used.

## The record

For now the record is the guide's **`record` page** in Docs: the status, each objective with its level and the answers
that count for it, and every question with what was expected, what you answered, the mark and whether you had a hint.
The agent reads it at the start of a sitting and publishes it again at the end (and after every five questions). You
can read it at any time.

The answers the agent wrote down before asking are files in the task's folder (`quiz/`), never in the repository.

## Learning threads

Behind the `learning` experiment (Settings → Experiments), the board has learning of its own: each **subject** of a
project has a **learning thread**, off the board's columns, where its agent teaches you and questions you, and the
board keeps the record (the objectives, every question and answer, and the levels) in its own tables rather than in a
`record` page. The thread's agent is told to load that record first, has both skills whatever is switched on, and
uses the board's learning tools: each question comes as a question card in the thread (with **Hint** and **I don't
know** on it), and the board, not the agent, says when the rule is met. The project's Learn page, where subjects are
made and listed, comes with the web's part of the feature; until then the skills work in a scratch task as described
above.
