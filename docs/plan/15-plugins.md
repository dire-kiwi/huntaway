# 15. Plugins

HE-34, 15 November 2026. A plugin adds to the board what the board would otherwise have to build in: an MCP server for
its agents, pages and HTTP routes, over a SQLite database of its own. The first one meant is the docs project's
(`dire-kiwi/docs`): the board's built-in documents copied the hosted docs site's features, and a plugin of the docs
project's replaces them, so the two stop drifting apart. This page is the API and how the board runs it. HE-42 made the
switch: the board is built with `@dire-kiwi/docs-huntaway` (below, The docs plugin), and its own documents are gone.

## What a plugin is

A package that default-exports `definePlugin({ id, name, version, description?, migrations?, make })` from
`@huntaway/plugin` (`packages/plugin`). It runs **in the server's process, on the server's `effect`** (a peer
dependency), so its code is written as the board's is: services, `Effect.fn`, schemas, tagged errors. The example,
`packages/plugin/src/example/notes.ts`, uses every part in one file; the demo board runs it.

- `id` (`[a-z][a-z0-9_]{0,31}`, not one of `RESERVED_IDS`: the board's server names and first path segments) names
  its MCP server (`mcp__<id>__<tool>`), its pages (`/<id>/…`), its routes (`/plugins/<id>/…`) and its data folder.
  It never changes once released: links and approval rules name it.
- `migrations`: `{ name, run }` in order. Each runs once, in a transaction, recorded in its database's own `migrations`
  table; one a newer build recorded is left alone. A migration may copy the board's own tables listed for its id
  (`PluginImport`, `plugins/start.ts`' `IMPORTABLE`: the `docs*`/`doc_*` tables for `docs`), so a feature moving out
  of the board keeps its data.
- `make`: built once as the server starts, after the migrations, with `SqlClient` (its database), `PluginHost` (the
  board's services), `HttpClient`, `FileSystem`, `Path` and the server's `Scope` (for a background fiber). It returns
  its parts: `mcp`, `pages`, `calls`, `routes`, each optional. A plugin that fails in a migration or in `make` is
  listed with its error and has none of its parts; the board starts without it.

### With the Rust server

A plugin is code for Node and its `effect`, which the Rust server ([17-rust.md](17-rust.md)) has neither of. It starts one
Node process beside itself, `apps/server/src/plugin-host.ts`, which builds the plugins as `apps/server` does and answers
for their tools, pages, calls and routes over lines of JSON, and asks the server for what `PluginHost` gives them. A plugin
doesn't know the difference. The process is started again if it ends, and without Node the board starts without plugins.

## Its database and files

`<data>/plugins/<id>/plugin.db` (SQLite through `@effect/sql-sqlite-node`, WAL, foreign keys on, 0600) and
`<data>/plugins/<id>/files/` (0700, `PluginHost.filesDir`) for what isn't rows (images may be either). One per plugin
per host, as the board's data is per host; data per profile is the plugin's to key by `profile_id`. The board's own
table in it is `huntaway_secrets` (below). The board's backups (`Backup`) don't cover it yet.

## MCP

`mcp: { tools, instructions?, preApproved?, maxRequestBytes? }`. A tool is `pluginTool(Tool.make(…), handler,
{ offer? })`: the same `effect/ai` tool the board's own are made of, its arguments decoded with its schema and its
result encoded. The server defines it with `McpServers.define` (`ServerName` is now any server name; the board's own
are `BuiltInServer`) and adds the tools wrapped as `RegisteredTool`s, so a call goes through `ToolCalls` like gh's:
at most once per call id, recorded in `mcp_calls`, the argument check. Each handler gets the call's `CallContext`:
the run, its task (id, key, title, kind, status), project and profile, whether it's a reviewer's.

- **Served to every run** on this host as an HTTP server in its `mcp.json` (`/api/mcp/<run>/<id>`, the run's secret),
  Claude's and Codex's, unless the project turns it off (denies `mcp__<id>`, or has a server of its own by that name:
  `usesServer`) — `ServedServers.plugins`, `pluginServers`.
- **Per run**: `instructions` may be a function of the run (`initialize` asks with the run's id), and a tool's `offer`
  decides whether a run is offered it (`tools/list`); a call of a tool not offered is refused.
- `preApproved`: its tools are called without asking (`--allowedTools mcp__<id>`, Codex's approved servers), for tools
  that only touch the plugin's own data, as the docs server's are. Otherwise each call asks, as any MCP server's do.
- Tools are read-only hinted by `Tool.Readonly`, as gh's. Plugins' servers answer `resources/list` and `prompts/list`
  with none.

## Pages

`pages: { nav?, settings?, task?, render }`. `render({ slot, path, query, task_id, session })` gives
`Page.html(html, { title })`, `Page.redirect(path)` or (for a task) `Page.empty`. The slots:

| Slot       | Where                                                                  | When                    |
| ---------- | ---------------------------------------------------------------------- | ----------------------- |
| `page`     | `/<id>/<path>`, the board's main area; a menu entry under Docs if `nav` | always                  |
| `settings` | Settings → Plugins, under the plugin's name                            | `settings` is set       |
| `task`     | a section of a task's key items and Details (HE-31), on its host; left out when `empty` | `task` is true |

The web app reads a page with `plugins.page` on the plugin's host, with the address's query string as `query` less the
board's own parameters (`task`, `side`, `compare`, `modal`; `router.ts`'s `pluginQuery`, HE-63). A page isn't kept
once nothing shows it, as other reads are for 10 seconds (`queries.ts`): a plugin can change its pages without an event
that says so (the docs editor's Save, before it goes to the document), so a page opened again is read again, and a new
frame gets one render, not an old one and then the new (Chromium leaves a sandboxed frame whose `srcdoc` is set twice
within a few milliseconds without a layout). It shows the HTML in a frame as documents are
(`components/plugins/frameSource.ts`): `sandbox="allow-scripts"` with no same origin, under `FRAME_CSP` (no network:
images are `data:`/`blob:` URLs, data comes through the bridge), WebRTC taken away. The frame's `:root` has the
board's theme as its own CSS variables (`--color-*`, `--font-*`), and `window.huntaway` is the bridge:

- `huntaway.call(method, payload, { host }?)` → a promise of the plugin's call's result, over `plugins.call` on its
  host, or on `host`, one of `hosts()`' (HE-139; any other is refused in the board);
- `huntaway.hosts()` → a promise of the hosts the plugin runs on (HE-139): the frame's own first (`self: true`), then
  every other connected host whose `plugins.list` has it running, in the board's order, each `{ id, name, self,
  profiles: [{ id, name }] }` (its own profiles: hosts match profiles by name, and a plugin keys its data by id);
  `huntaway.onHosts(listener)` is given the list again when it changes (`pluginPeers`, `pluginPeersAtom`);
- `huntaway.navigate(path)` and `huntaway.openTask(id)`, after the user's own click in the frame;
- `huntaway.onEvent(listener, { everyHost }?)` for the plugin's events, `listener(event, host)`: the frame's host's,
  or with `everyHost` those of every host `hosts()` lists (HE-139);
- `huntaway.context`: `{ host, plugin, slot, path, task_id }`.

HE-139 is for the docs plugin's Docs page, which with these lists the documents of the profile of the same name on
every host the board shows, each opening on its own host (`/docs/<that host's profile id>/d/<slug>/`, below), since
its 0.6.0 (HE-157, [The docs plugin](#the-docs-plugin-he-42)).

Links in the page follow the documents' rules: the board's own paths open in the board (after a click), others in a
new tab. A `settings` or `task` frame is as tall as its page. A plugin page's links that name a path are best absolute
(`/notes/<profile id>`): in a `srcdoc` frame a relative link resolves against the board's current address.

The first path segment of a board URL that isn't one of the board's own is a plugin's (`router.ts`), so a plugin's
links are stable and shareable: `<board public URL>/<id>/<path>` (`PluginHost.pageUrl`). `/docs/…` is the docs
plugin's (HE-42), at the paths the built-in documents had, so the links agents were given keep working.

A page is the page's own host's, except one whose path starts with a profile's id (`/docs/<profile id>/…`, as every
document's does): that is the host's that has the profile (the page's own first, where two have one id;
`pluginHost` in `packages/client/src/logic/plugins.ts`, HE-60). So a document of a host the hub links opens there, not on the hub, which
has no such profile. Until the board is loaded, a path naming a profile no host has shown yet waits.

A plugin's page opened from another of the board's pages (a task's link to a document, the sidebar from a board) has
**‹ Back to <that page>** in its header (HE-86), beside the page's own links (the docs plugin's "All documents"): its
task's key, project's or profile's name, or "Back". It is the page before the first of the plugin's pages, kept while
moving between them and by their redirects, in the history entries' state (`router.ts`' `cameFrom`, `state/route.ts`'
`useCameFrom`), so a reload or the browser's back and forward keep it; a page opened from outside the board has none.

## On the phone

HE-99: the phone app (`apps/mobile`, [09-frontend.md](09-frontend.md#the-phone-app)) shows a plugin's pages too: the
`page` slot as a screen of its own (`app/page.tsx`; the docs plugin's home is the Docs tab), the `task` slot in a
task's Details, and not `settings`. `components/pluginFrame.tsx` is the web's `PluginFrame` over again: `plugins.page`
on `pluginHost`'s host (now in `packages/client/src/logic/plugins.ts`, for both apps), read again on the plugin's
events, and the same bridge (`call`, `hosts`, `onHosts`, `navigate`, `openTask`, `onEvent`, `context`).

- **The frame** is a web view (`react-native-webview`, `components/frameView.tsx`) given the page as text, at
  `about:blank`: no origin, and no storage, cookies, cache, files, geolocation or second window. The page is built by
  `logic/frame.ts`' `frameDocument`: `FRAME_CSP` before anything else (so the network is held as in the board's
  frames), then WebRTC taken away and Trusted Types' default policy, the bridge, the theme (`theme.ts`' `frameVars`,
  the board's `--color-*` and `--font-*`) and a `viewport`. The scripts are text there, not functions turned to text
  as in `frameSource.ts`: Hermes keeps bytecode, so `String(fn)` has no source. A change to the bridge or to
  `htmlFrame.ts`' `noWebRtc` is made in both.
- **The bridge's transport**: the page posts JSON text through `ReactNativeWebView.postMessage`, and the app answers
  with `injectJavaScript` calling `__huntawayDeliver`. On the app's web build (a check on a computer; the web view has
  no web) the frame is a sandboxed `<iframe>` and the same script uses `postMessage` (`frameView.web.tsx`).
- **Nothing the page loads goes anywhere**: the web view is asked about every load (`originWhitelist` is `*`, since
  the library hands an address off its list to the browser) and allows only `about:blank` and `about:srcdoc` (a
  mockup's frame), and `setSupportMultipleWindows` is off, since a new window would open in the browser.
- **Links** reach the app as messages, resolved by the page against its address on the board under an origin that is
  nobody's (`http://board.invalid/<plugin>/<path>`, `logic/links.ts`), so a relative link is the plugin's and an
  absolute path the board's. A plugin's page and `/t/<id>` open in the app; a profile's `/docs/<profile id>` is the
  Docs tab, on that profile; the board's other pages and other sites go to the browser, **asked about first** (a
  sheet with the whole address): the app can't tell the user's tap in a web view from a script's, as the board does
  with `userActivation`, and a page could put what it shows into an address. A page may move the app at most once in
  700 ms.
- **A page loaded again keeps its place**: a plugin's event that says `reload` (an answer saved, a comment added) gives
  the frame a new page, so a page that fills its frame says where it is scrolled to and the next one starts there
  (`frameDocument`'s `y`, as `htmlFrame.ts`' `keepPlace`); answering a form's fields down a long document would
  otherwise go back to its top each time.

## Calls and events

`calls: { [method]: pluginCall({ scope, payload, success, handle }) }`. `plugins.call` needs `read`, and the method's
own `scope` (`read`, `operate`, `settings`) is checked against the session (`Forbidden`). A failure is the plugin's
`PluginError` (`not_found`, `invalid`, `conflict`, `unavailable`, `forbidden`, `failed`), on the wire `PluginFailed`.

`PluginHost.emit({ topic, profile_id?, data?, reload? })` is a board event, `{ type: "plugin", plugin, topic,
profile_id, data, reload }`. The client keeps each plugin's latest (`HostBoard.plugins`, `pluginEventAtom`), its
frames get it, and one with `reload` renders its pages again (`plugins.page`'s trigger). Events are hints, not a log.

## Routes

`routes: [{ method, path, auth?, handle }]` at `/plugins/<id><path>` (`http/plugins.ts`), for what isn't a page (an
export, a webhook). `board` (the default) needs the board token as a bearer token; `public` answers anyone who
reaches the board, and checks what it needs itself. `PluginHost.boardUrl` (and `pageUrl`) is the Public URL setting,
else `http://127.0.0.1:<the port the server listens on>` (`Listening`, so a test server's `--port 0` gives its real
port, HE-63): the docs plugin's upload URLs are made from it.

## The board's services (`PluginHost`)

The board's address (`boardUrl`: its Public URL setting, else its own) and `pageUrl(path)`; `profiles`, `profile(id)`,
`task(id or key)`, `project(id)`; `sendToTask(task, text)` (as the board sends: steers, queues or starts a run;
refusals as `PluginError`s); `emit`; `secrets.get/set/remove(profile | null, name)`, kept in the plugin's database's
`huntaway_secrets` and read as `Redacted`; `hostId`, `hostName`, `filesDir`. Outbound HTTP is `HttpClient`.

## Installing

A plugin is a dependency of `apps/server` (a GitHub release's tarball URL: there is no registry), imported in `apps/server/src/plugins/installed.ts` and listed there; `InstalledLive` (Main.ts) gives that
list, plus `notes` on a demo board. Being a dependency, it can have native or WebAssembly dependencies of its own
(pnpm installs them), and it ships in a release with the server. Tests give their own list
(`TestBoard(overrides, plugins)`).

## The server's side

`apps/server/src/plugins/`, after `mcp` in the dependency order (06-server.md): `InstalledPlugins` (the list),
`start.ts` (folder, database, migrations, `make`), `host.ts` (`PluginHost` over `Identity`, `HostSettings`,
`ProfileRepo`, `ProjectRepo`, `TaskRefs`, `Runs`, `Events`), `Plugins` (starts them in order, defines their servers,
answers `plugins.*`, holds their routes). Transports: `rpc/plugins.ts`, `http/plugins.ts`. Contract:
`packages/contracts/src/plugin.ts`, `rpc/plugins.ts` (`PluginRpcs`, in `HostRpcs`), the `plugin` event. Web:
`components/plugins/` (`PluginPage`, `PluginFrame`, `frameSource.ts`), `layout/sidebar/PluginEntries`,
`settings/Plugins`, `task/view/details/PluginSections`.

## Asked for by the docs project, and where it stands

The docs project's agent (DOC-14) listed what a docs plugin needs. Done here: an MCP server named by the plugin with
per-run tools and instructions and the run's context; a project turning it off; top-level and nested pages with
stable links; the board's theme in a sandboxed frame under a strict policy that can talk to the board (links, open a
task, calls, events); a slot on the task page; a SQLite database per plugin per host with its own migrations; a files
folder; copying the board's docs tables in a migration; sending to a task; looking up tasks and profiles; live events;
the session (the board has one user: what it knows is the session's kind and scopes); per-profile secrets; outbound
HTTP; a Settings section; calls routed to the plugin's host as every RPC is; TypeScript with native or WebAssembly
dependencies, installed from a tarball.

## The docs plugin (HE-42)

`@dire-kiwi/docs-huntaway` (dire-kiwi/docs, `huntaway/`; DOC-16), installed from its `huntaway-v<version>` release's
tarball and listed in `installed.ts`. Its id is `docs`, so `docs` is off `RESERVED_IDS`, and the board's own documents
are gone: `apps/server/src/docs`'s `Docs`, `DocRepo`, `DocImages`, `DocsRender`, `HostedDocs`, `DocsSiteRepo`, the
`docs` built-in server (`BuiltInServer`, `ServedServers.docs`, its 64 MiB limit: the plugin's `maxRequestBytes`), the
`docs.*` RPCs and their contract, the Docs page, its route and sidebar entry, and the demo board's document. What
stays the board's:

- **Its tables.** `docs*`/`doc_*` stay in the board's schema, written by the legacy import (`importLegacy`'s `docs`
  family), so a switch from the old server carries documents over: the plugin's first migration copies them
  (`IMPORTABLE`). Nothing else reads or writes them. That migration runs once per plugin database, so a plugin's data
  (`plugins/`) is the board's it was copied from: `import-legacy --replace` and `scripts/switch-board.sh` set it aside
  with `board.db` (`REPLACED_FILES`) and `--undo` puts it back, and `scripts/copy-live-board.sh` removes it with
  `board.db`, so the plugin copies the imported tables on the next start (`tests/e2e/docs.test.ts`).
- **The note.** A run whose launch serves a server named `docs` (`RunTold.docsServer`) is still told to publish
  write-ups there (`prompts/docsNote.ts`); the plugin's own instructions say how.
- **Links.** A thread's links to `/docs/<profile id>/d/<slug>/` and a `publish_document` call's result open in the
  board as the plugin's page (`task/thread/docLinks.ts`), showing the slug where they showed the title.
- **Old hosts' events.** `docs`, `doc_comments` and `docs_site` stay in `BoardEvent`, which has no catch-all member,
  so a stream from a host before HE-42 still decodes; the web ignores them.

At 0.3.0 (HE-63; DOC-17 to DOC-23) it also has: form fields' answers saved on the board, a document editor with
drafts, mockups (HTML pages) in a design editor, and image files uploaded over HTTP (`create_upload_url`, then the
plugin's public route `/plugins/docs/uploads/<token>`) and named by id in a publish. The plugin API is the same; the
board had to give pages their query string (a mockup's `?details=1` is its document's page, the design editor without
it), read a page again each time it opens, and make `boardUrl` from the port it listens on. The design editor's frames
for mockups are `srcdoc` frames inside the plugin's, which `FRAME_CSP`'s
`frame-src 'none'` doesn't hold (they load nothing), each under its own nonce policy on top of the inherited one
(`tests/e2e/docs.test.ts` uploads an image and publishes it; the editors were tried in a browser).

At 0.4.0 (HE-114; DOC-21) only its look changed: renderer 0.7.0's "print" look for pages and the doc components, with
light and dark. The plugin maps the renderer's variables to the board's (`READER_VARS`: `--color-line-strong`,
`--color-panel-2`, `--color-accent`, `--font-sans`, `--font-mono` and the rest, all of which `boardVars` gives the
frame) and sets `color-scheme:inherit`, so a page takes the board's dark theme rather than the reader's system setting.
It loads no fonts (the hosted site's aren't in the package), so the board's frame needs nothing new from `FRAME_CSP`.

At 0.5.0 (HE-136; DOC-28, on renderer 0.8.0 with DOC-26's Mermaid diagrams) its pages look as the hosted site's do:
they carry the site's whole stylesheet (in `@layer site`, so the `color-scheme` `boardVars` puts on the frame's `:root`
still wins and a page is light or dark as the board is) and its markup, a document's page menu with the headings of
the page shown, and the site's fonts, loaded from cdn.jsdelivr.net, which `FRAME_CSP`'s `font-src` already allows. It
no longer maps the board's `--color-*` variables (`READER_VARS` is gone), so only the colour scheme reaches its pages.

At 0.6.0 (HE-157; DOC-29, on the same renderer) its home lists every connected host's documents. The page comes with
its own host's; its script then finds each other host's profile of the same name in `huntaway.hosts()`, calls `doc.list`
there and swaps in its own host's `home.render` of them all, in one tree of folders or labels. It does so again on
`onHosts` and on another host's `documents` event. Another host's document has a chip with that host's name; a folder's
**Rename** moves only the page's own host's documents; and a host whose call fails (one whose plugin is older than 0.6.0
has no `doc.list`) is named in a line under the list (`apps/web/tests/ui/docsOnLinkedHost.test.mjs`).

Updating it is a new release in dire-kiwi/docs (`render-v…` first if it needs a new renderer, then `huntaway-v…`) and
the tarball URL bumped in `apps/server/package.json`. pnpm records no `integrity` for a tarball that is only a
dependency's (the renderer is the plugin's), and `pnpm deploy` (`scripts/package-server.sh`) refuses one without: put
the renderer's in `pnpm-lock.yaml` by hand, `sha512-` and the base64 of its tarball's SHA-512 (`openssl dgst -sha512
-binary <tgz> | base64 -w0`), which later installs keep. (pnpm 10.34 recorded the 0.6.0, 0.7.0 and 0.8.0
renderers' itself, HE-63, HE-114 and HE-136, but dropped 0.8.0's when only the plugin was bumped, HE-157: check that the
lockfile has it, and that it matches.)

## What's next

- `@huntaway/plugin` published as a tarball on releases, so a plugin outside this repository has its types.
- A plugin's pages on another host than
  the page's own other than by a profile's id in the path (the frame takes a `host`; the menu shows the page's own
  host's; a page reaches the plugin on other hosts through the bridge since HE-139), plugins in backups, and a
  plugin's Settings section on the phone.
