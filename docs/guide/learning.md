# Learning a project, or anything else

Agents write most of the code in a project, and reading their summaries tells you what changed, not whether you
understand it. Learning fixes that, one subject at a time: an agent writes you a **guide** to a subject of a project,
which you read on the board with the real code in front of you, then **quizzes** you on it until you know it.

A **subject** is sized to be learnt in a few sittings: "Roadbook: the language", "Roadbook: how a chart runs", not
"Roadbook". A project can have as many subjects as you like, each learnt on its own. A subject needn't be a part of a
project either: "Rocket engines: the turbopump" is learnt the same way, from sources the agent finds and reads
([A subject that isn't a part of a project](#a-subject-that-isnt-a-part-of-a-project), below).

Learning is an experiment: switch it on in Settings → Experiments (**Learning**).

## The Learn page

With the experiment on, each project's row in the sidebar has a **Learn** button (the mortarboard, shown as you point
at the row, and always on a phone), and the sidebar has **Learn** under the profile's pages, which lists the subjects of
all its projects and its subjects of **no project**, each with its project's name or "No project". A project's Learn
page lists its subjects, each with:

- its status: **Learning**, **Paused** (you stopped, and the record kept your place) or **Known**;
- how many of its objectives are **solid**, **shaky** and **new**, as a bar and in words;
- when you last sat it, its **Guide** once it has one, and **Docs** if it refers to a Docs document;
- **Continue** (or **Open**, once it's known), which opens the subject's page. "A question is waiting" means its
  agent has asked and it's your turn.

**New subject** (on a project's Learn page, or the profile's, where you pick the project) asks for:

- on the profile's page, the **project**: **No project** (chosen at first) for a subject that isn't a part of one,
  or one of the profile's projects. A subject of a project is learnt from its repository; one of no project from
  sources the agent finds and reads;
- a **name**: one part of the project, small enough for a few sittings ("Roadbook: the language"), or one subject of
  that size ("Rocket engines: the turbopump", not "Rocket engines");
- **what it should cover, and what for**, in your own words: what's in, what's out, what you want to be able to do;
- **Docs to work from**: _None_, or _A Docs document_, with a link to a document that already covers the subject (or
  its slug). The agent reads it first; the guide it writes is still the board's own;
- two **models** (below): the **thread's model**, which talks with you, and the one for the **guide and questions**.

**Start learning** makes the subject and its thread, starts the thread, and opens the subject's page. Starting,
pausing or removing one subject leaves the others as they are.

### Two models

A subject can use two models, one for each kind of work:

- The **thread's model** talks with you: it asks the questions, marks your answers, answers what you ask on the guide
  and says what was right. A fast model keeps a sitting moving. Left at _Default model_, it is the project's, then the
  profile's, then the host's, as for any task.
- The **guide and questions** model reads the code, writes and publishes the guide and prepares each question with
  its answer. The thread hands it that work as a subagent (`learning-builder`) and waits for what it returns, so you
  see its steps in the thread's folded working and beside the subject, with the agent's other subagents. It gives each
  question's answer to the board, not to the thread, so what it returns doesn't hold the answers. Left at _Same as the
  thread_, the thread does all of it itself.

Pick both in **New subject**. Afterwards, the thread's model is beside its message box, as in any thread, and the
guide and questions model is in the subject's column, under its levels (**Guide and questions**). A change applies
from the thread's next turn. The second model needs a thread on Claude Code: a subject whose thread runs on Codex or
an ACP agent isn't offered it, and its thread builds for itself.

## A subject's page

Three things: the **Guide**, the **Thread** where its agent talks to you and quizzes you, and the subject's
**objectives** beside the thread.

When a subject starts, its agent asks what the guide is for and what you know already (each has a default, so
"defaults" is an answer), reads the code, the project's documentation, its tests and the board's tasks that built the
subject, then shows you an outline and five to nine objectives in the thread. Change them there: what to leave out,
what is missing, which matter most. Then it writes the guide and publishes it to the Guide tab.

## The guide

The **Guide** tab is the guide: its pages listed on the left, the one you're reading beside them. A guide usually has
an `index` (the subject in a paragraph, a diagram of its parts, the objectives), a page for each idea (why it exists,
how it works, the code, a worked example, what trips people up, questions to check yourself), a walkthrough of one
thing followed end to end, and exercises.

### The code is in editors

Where a page is about some code, the code is there in an **editor on the real file**: one of the project's repository
(marked _repository_), or one the agent wrote for an exercise (_exercise_). The lines the page is about are marked.

- **Point at a name** to see what it is. **Ctrl+click** it (or F12) to go to where it's defined: another file opens in
  the same editor, with **Back** to return. This comes from the language's own **language server**, running on the
  host in the project, so it knows the whole project, not just the file. The editor's toolbar says which is running.
- **Change the code** to try something. What the language server makes of it shows as you type (a red underline, with
  the reason when you point at it). Your change is **your own copy**, kept for the subject: the project's file is
  never touched. **Reset** drops your copy and shows the file as it is.
- **Check my work** (the list button, once you have changed a file) asks the agent to run what you wrote and say what
  it found, under the editor.
- The corner button makes an editor taller.

The host needs the language server for the file's language. TypeScript and JavaScript work in a project that has
TypeScript 7 or later installed (or with `typescript-language-server` on the host); Rust needs `rust-analyzer`, Go
`gopls`, Python `pyright` (or `basedpyright`, or `pylsp`), C and C++ `clangd`. Without one, the editor still shows and
edits the file, and says "no language server" (point at it for what to install).

### Ask about anything

**Select some text** of a page and choose **Ask about this**: write what you want explained, and send it (Ctrl+Enter).
Your question goes under that paragraph, with the passage marked, and the subject's agent answers there, from the code.
You can **Reply** to ask more, **Resolve** a question to fold it away, or delete it. In an editor, the question button
asks about the lines you selected. **Ask about this page**, at its end, asks about the page as a whole.

The agent that answers is the one that wrote the guide and is quizzing you. If your question shows that the guide was
unclear or wrong, it changes the page too.

Under a "Check yourself" question, **Show the answer** opens the answer when you have thought about it.

## A subject that isn't a part of a project

Anything you'd like to learn that has no repository on the board: rocket engines, a spoken language, a piece of
maths, how a protocol works. Make it on the profile's Learn page: **New subject**, with **No project** chosen. Both
skills have a section for it, and the guide, the rule, the kinds of question and the record are the same. What
changes:

- **Sources take the repository's place.** The agent searches for and reads sources in the sitting (textbooks and
  lecture notes, standards, papers, the documentation of whoever makes the thing), keeps a numbered list of them, and
  cites the source beside each statement. The guide's first page lists them, with the date they were read, where a
  project's guide names its commit. It doesn't write from memory: if it can't read the web and you gave it no
  documents, it says so and asks for sources.
- **The guide's editors are on files the agent wrote**: a script that works an example's numbers out, an exercise's
  starter. There is no repository's file to show. A page without code has none.
- **Each answer is established before it's asked**, from a source the agent reads again in that turn, or by working
  it out: a calculation is run as a small script, not done in its head. A question it can establish neither way isn't
  asked.
- **The kinds mean what they can**: Read is a passage, a diagram, a table or some figures; Find is the part or the
  step where something happens; Predict is what happens, or what the value is, for given inputs; Fix is a faulty
  statement, calculation or piece of code; Write is a calculation, a derivation, a short design or code. An objective
  has an applied kind (Predict, Fix, Write) only where an answer can be checked by working it out or running it.
- **Feedback points to the guide's page and the source**, in the place of a file and a line, and a mark you contest
  is decided by reading the source again.

Its thread is in no project (its key is `S-<n>`, numbered with the profile's scratch tasks), and it isn't on the
profile's board: the profile's Learn page is where it is. Its agent has the two skills, and whatever skills and MCP
servers **the profile switches on** in Settings → Skills and MCP (a search server, say). For the reading, it uses its
agent's own web search and fetch, which ask you first unless the thread's mode allows them.

## The quiz

The **Thread** tab. The agent questions you one at a time, on the objective you are weakest on, each a step harder
than the last you got right. It makes each question from the repository as it is, establishes the answer before it
asks, and runs the code you write.

The kinds: **Pick** (choose an option), **Find** (where something is, or where a change goes), **Read** (what some
code does), **Explain** (why it is so), **Predict** (what happens for given inputs), **Fix** (what is wrong with broken
code, and the correction) and **Write** (code that does what is asked). Predict, Fix and Write are the **applied**
kinds: the agent checks them by running something. The first sitting starts with four or five quick questions, to find
what you know already.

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
expected** the answer the agent established before asking, which the page is never sent before the mark.

Asking about the guide while a question waits doesn't answer it: the agent answers on the guide, and the question's
card opens again in the thread.

What you can say in the thread instead of an answer:

| You say                            | It                                                                               |
| ---------------------------------- | -------------------------------------------------------------------------------- |
| **stop**                           | Pauses the subject and says where you are. Continue on the Learn page carries on |
| "I think that was right, because…" | Reads the code again, and changes the mark or shows you the line that decides it |

`/new` in the thread starts a fresh conversation on the same subject, and loses nothing: the board keeps the record.

The agent's working (what it reads and runs to prepare a question and to mark your answer) is **folded** in a
learning thread, always, the turn still running included, so the answer isn't on the page before you give yours. Click
a "Worked · 4 steps" row to open it.

## The objectives, and knowing a subject

Beside the thread (on a phone, the thread's **Objectives** tab): each objective with its level. Click one for where it
is in the code (for a subject of no project, in the guide and its sources: a link opens), what the rule still wants of it ("1 more right answer without a hint, of a kind other than Pick"), and
every question asked on it, with your answer, the mark and the feedback. The final task is listed on its own.

Each objective is **new** (not asked yet), **shaky** (asked, not solid) or **solid**: two right answers without a
hint, of two different kinds, not one straight after the other, and one of them applied if the objective can be. A
wrong answer makes a solid objective shaky again. When every core objective is solid, the agent gives one larger
**final task** across them; when that passes, you know the subject, and it sums up what you know and what to learn
next.

The agent marks each answer, and the board, not the agent, says when the rule is met.

**Remove subject** (at the bottom of the objectives, after asking) deletes the subject, its thread, its guide and its
record.

## The skills

The agent works by two skills the board ships, **`learning-guide`** and **`learning-quiz`** (they are in this
repository, in [`skills/`](../../skills/)). They are **built in**: Settings → Skills and MCP lists them under _Built
into the board_, and a subject's learning thread has both whatever is switched on. A skill of yours with the same
name takes the place of a built-in one: add a global skill (or a skill source) named `learning-quiz` to try a changed
version, or a project's own skill of that name for one project.

Both work only in a subject's thread, where the board keeps the guide and the record: in another task they say to
start the subject on the Learn page.

On the phone app a question shows as its text in the thread, with Hint and I don't know as choices and a box for your
answer; the guide isn't on the phone yet.
