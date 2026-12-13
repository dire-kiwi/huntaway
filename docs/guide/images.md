# Generated images

Agents can generate and edit images (an icon, an illustration, a texture, concept art) with your Antigravity account or with GPT Image via your Codex account.
Ask for one in a task: "draw a sheepdog for the empty state, 16:9", or ask to edit an image from the project's gallery,
the repository, or a pasted attachment: "make the sky dusk instead of midday". It works whatever agent the task runs
on: Claude Code, Codex or an ACP agent. An image usually takes 20 seconds to a minute, and uses the configured account's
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

Either (or both) on the host the project is on:

- **Antigravity**: Google's Antigravity CLI, signed in (`agy`). You don't need an Antigravity agent on the board. If the
  project or its profile has one (Settings → _Agent configs_), its images come from that account, else from the host's
  own `agy`. Set `HUNTAWAY_ANTIGRAVITY_BIN` in the server's environment if `agy` isn't on its `PATH`.
- **GPT Image (Codex)**: OpenAI's Codex CLI, signed in (`codex login`), with built-in image generation enabled. If the
  project or its profile has a Codex config (Settings → _Agent configs_), its images come from that account's
  `CODEX_HOME`, else from the host's own `codex`. Set `HUNTAWAY_CODEX_BIN` (or `--codex-bin`) if `codex` isn't on its
  `PATH`.

When both are installed, choose the default under the host's settings (**Agent defaults → Image generator**: Automatic,
Antigravity, or GPT Image (Codex); Automatic uses Antigravity first and falls back to GPT Image). An agent can also
pick a specific backend for a single call with `generator: "antigravity"` or `generator: "gpt_image"`.

Agents get the tools as the `images` MCP server, from the first run after either CLI is there, and use them without asking.
To keep a project's agents from it, turn off `images` under MCP servers in its settings (_Turn off another by name_). Reviews, workflow steps and threads
in no project don't have it.

Antigravity runs each image as a conversation of its own (visible in its history) with all permissions declined. Codex
runs each image in an ephemeral read-only `codex app-server` thread with shell, patch, web search, apps, and all MCP
servers disabled.
