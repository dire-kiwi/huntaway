# Learning a project, or anything else

Agents write most of the code in a project, and reading their summaries tells you what changed, not whether you
understand it. Learning is two skills that fix that, one subject at a time. A subject needn't be a part of a project
either: "Rocket engines: the turbopump" is learnt the same way, from sources the agent finds and reads
([A subject that isn't a part of a project](#a-subject-that-isnt-a-part-of-a-project), below).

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

Two experiments make the quiz better in a scratch task (Settings → Experiments; a learning thread, below, needs
neither):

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

## A subject that isn't a part of a project

Anything you'd like to learn that has no repository on the board: rocket engines, a spoken language, a piece of
maths, how a protocol works. Both skills have a section for it, and the rule, the kinds of question and the record
are the same. What changes:

- **Sources take the repository's place.** The agent searches for and reads sources in the sitting (textbooks and
  lecture notes, standards, papers, the documentation of whoever makes the thing), keeps a numbered list of them, and
  cites the source beside each statement. The guide's first page lists them, with the date they were read, where a
  project's guide names its commit. It doesn't write from memory: if it can't read the web and you gave it no
  documents, it says so and asks for sources.
- **Each answer is established before it's asked**, from a source the agent reads again in that turn, or by working
  it out: a calculation is run as a small script, not done in its head. A question it can establish neither way isn't
  asked.
- **The kinds mean what they can**: Read is a passage, a diagram, a table or some figures; Find is the part or the
  step where something happens; Predict is what happens, or what the value is, for given inputs; Fix is a faulty
  statement, calculation or piece of code; Write is a calculation, a derivation, a short design or code. An objective
  has an applied kind (Predict, Fix, Write) only where an answer can be checked by working it out or running it.
- **Feedback points to the guide's page and the source**, in the place of a file and a line, and a mark you contest
  is decided by reading the source again.
- The guide's document is `learning-<subject>`, in the Docs folder **Learning**.

Where to start one:

- **On the Learn page** (below, with the `learning` experiment): the profile's Learn page, **New subject**, with
  **No project** chosen. This is the better way: the board keeps the record, and the thread has both skills without
  switching anything on.
- **In a scratch task in no project**: _New task_, **Scratch**, no project, then `/learning-guide Rocket engines: the
  turbopump` and later `/learning-quiz …`, as above. A scratch task in no project is given none of the board's
  skills, so this works only where the two skills are your agent's own, in its configuration folder.

## On the Learn page

Behind the `learning` experiment (Settings → Experiments), the board runs learning itself: each **subject** (of a
project, or of no project) has a **learning thread**, off the board's columns, where its agent teaches you and questions you, and the
board keeps the record (the objectives, every question and answer, and the levels) in its own tables rather than in a
`record` page. The thread's agent loads that record first in every sitting, has both skills whatever is switched on,
and the board, not the agent, says when the rule is met.

### The Learn page

With the experiment on, each project's row in the sidebar has a **Learn** button (the mortarboard, shown as you point
at the row, and always on a phone), and the sidebar has **Learn** under the profile's pages, which lists the subjects of
all its projects and its subjects of **no project**, each with its project's name or "No project". A project's Learn
page lists its subjects, each with:

- its status: **Learning**, **Paused** (you stopped, and the record kept your place) or **Known**;
- how many of its objectives are **solid**, **shaky** and **new**, as a bar and in words;
- when you last sat it, and its **Guide** (the Docs document) once it has one;
- **Continue** (or **Open**, once it's known), which opens the subject's page. "A question is waiting" means its
  agent has asked and it's your turn.

**New subject** (on a project's Learn page, or the profile's, where you pick the project) asks for:

- on the profile's page, the **project**: **No project** (chosen at first) for a subject that isn't a part of one,
  or one of the profile's projects. A subject of a project is learnt from its repository; one of no project from
  sources the agent finds and reads;
- a **name**: one part of the project, small enough for a few sittings ("Roadbook: the language"), or one subject of
  that size ("Rocket engines: the turbopump", not "Rocket engines");
- **what it should cover, and what for**, in your own words: what's in, what's out, what you want to be able to do;
- the **guide**: _Write one first_ (the agent proposes an outline and objectives, you correct them, and it writes and
  publishes the guide), or _Use an existing guide_, with a link to the Docs document (or its slug);
- two **models** (below): the **thread's model**, which talks with you, and the one for the **guide and questions**.

**Start learning** makes the subject and its thread, starts the thread, and opens the subject's page. A project can
have as many subjects as you like, and so can a profile of subjects of no project, each learnt on its own: starting,
pausing or removing one leaves the others as they are.

A subject of no project has its thread in no project (its key is `S-<n>`, numbered with the profile's scratch tasks),
and it isn't on the profile's board: the profile's Learn page is where it is. Its agent has the two skills, the
board's `docs` server as every thread has it, and whatever skills and MCP servers **the profile switches on** in
Settings → Skills and MCP (a search server, say). For the reading, it uses its agent's own web search and fetch, which
ask you first unless the thread's mode allows them.

### Two models

A subject can use two models, one for each kind of work:

- The **thread's model** talks with you: it asks the questions, marks your answers and says what was right. A fast
  model keeps a sitting moving. Left at _Default model_, it is the project's, then the profile's, then the host's, as
  for any task.
- The **guide and questions** model reads the code, writes the guide and prepares each question with its answer. The
  thread hands it that work as a subagent (`learning-builder`) and waits for what it returns, so you see its steps in
  the thread's folded working and beside the subject, with the agent's other subagents. It gives each question's
  answer to the board, not to the thread, so what it returns doesn't hold the answers. Left at _Same as the thread_,
  the thread does all of it itself, as before.

Pick both in **New subject**. Afterwards, the thread's model is beside its message box, as in any thread, and the
guide and questions model is in the subject's column, under its levels (**Guide and questions**). A change applies
from the thread's next turn. The second model needs a thread on Claude Code: a subject whose thread runs on Codex or
an ACP agent isn't offered it, and its thread builds for itself.

### A subject's page

The subject's thread, with its **objectives** beside it (on a phone, the thread's **Objectives** tab). Each objective
shows its level; click it for where it is in the code (for a subject of no project, in the guide and its sources: a
link opens), what the rule still wants of it ("1 more right answer without a hint, of a kind other than Pick"), and
every question asked on it, with your answer, the mark and the feedback. The
final task is listed on its own. **Remove subject** (at the bottom, after asking) deletes the subject, its thread and
its record; its guide stays in Docs.

The agent's working (what it reads and runs to prepare a question and to mark your answer) is **folded** in a
learning thread, always, the turn still running included, so the answer isn't on the page before you give yours. Click
a "Worked · 4 steps" row to open it.

### The question card

Each question comes as a card in the thread: its number, kind and the objectives it tests (or **Final task**), and the
question, with its code highlighted. How you answer depends on the kind:

- **Pick**: its options as chips; pick one, then **Answer**.
- **Write** and **Fix** (and any question with starter code): a monospace box with the starter code in it. Tab
  indents, Shift+Tab takes an indent off.
- The others: a text box.

**Answer** (or Ctrl+Enter) sends it; a card is answered once. **Hint** asks the agent for a hint: it opens the card
again with the hint on it, and a right answer then counts as hinted. **I don't know** is marked wrong: you get the
explanation, and the question comes back later in another form. You can also reply in the thread instead: the agent
marks what you wrote, and the card shows "answered in the thread". A card the conversation moved past shows as not
answered.

Once marked, the card shows the mark (correct, partly right, wrong), the feedback, and under **The answer it
expected** the answer the agent wrote down before asking, which the page is never sent before the mark.

Stopping is saying so in the thread ("stop"): the agent pauses the subject, and Continue on the Learn page carries on
where you were. `/new` in the thread starts a fresh conversation on the same subject, and loses nothing.

On the phone app a question shows as its text in the thread, with Hint and I don't know as choices and a box for your
answer: the card itself comes to the phone later.
