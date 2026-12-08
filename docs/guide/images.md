# Generated images

Agents can generate and edit images (an icon, an illustration, a texture, concept art) with your Antigravity account.
Ask for one in a task: "draw a sheepdog for the empty state, 16:9", or ask to edit an image from the project's gallery,
the repository, or a pasted attachment: "make the sky dusk instead of midday". It works whatever agent the task runs
on: Claude Code, Codex or an ACP agent. An image usually takes half a minute to a minute, and uses your Antigravity
quota.

Each generated or edited image shows in the thread in place of the call that made it (edits create a new image, leaving
the original untouched). Click it to see it at full size, with what it was asked for, and to download it. The agent
sees it too, and gets a copy in the task's temp folder, so it can put the file in the repository when you ask for that.

## A project's gallery

The images button in a project's board header (beside its settings) opens its **gallery**: every image the project's
tasks generated, the newest first, each with the task that made it. Agents in the project can look through it too, and
fetch an image another task made.

An image is attached to the task that generated it, and shows under _Images_ in that task's details. The paperclip in the
gallery takes it off the task or puts it back; it stays in the gallery either way. An agent can keep a draft off its task
itself. The bin removes an image from the gallery and the task; the thread that made it still shows it. Deleting a task
leaves its images in the gallery, and deleting a project deletes them.

## What it needs

Google's Antigravity CLI, signed in, on the host the project is on: install `agy` and run it once to sign in. You don't
need an Antigravity agent on the board. If the project or its profile has one (Settings → _Agent configs_), its images
come from that account, else from the host's own `agy`. Set `HUNTAWAY_ANTIGRAVITY_BIN` in the server's environment if
`agy` isn't on its `PATH`.

Agents get the tools as the `images` MCP server, from the first run after `agy` is there, and use them without asking.
To keep a project's agents from it, turn off `images` under MCP servers in its settings (_Turn off another by name_). Reviews, workflow steps and threads
in no project don't have it.

Each image is a conversation of its own in Antigravity, so you'll see them in its history. It's told only to make the
image, and the board declines anything it asks permission for.
