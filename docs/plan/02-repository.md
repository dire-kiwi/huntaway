# 2. Repository: layout, dependencies, toolchain

## Layout

A pnpm workspace with Vite+ (`vp`) as its toolchain and a Cargo workspace for the shim, as the old repository has.
The differences are the three packages under `packages/` and the desktop shell getting an app of its own.

```
apps/
  server/                 the server (package huntaway-server)
    bin/huntaway          the launcher: sh, carried over; keeps the PID, restarts on a crash, execs on exit 75
    src/
      entry.ts            what the launcher runs: turns on Node's compile cache, then loads bin.ts (HE-71)
      bin.ts              entry point: the CLI, its commands' flags; loads what runs a command when it runs
      serve.ts            `serve`: boots `Main.ts`
      Main.ts             composition root: every layer, in startup order
      cli/                one file per subcommand (rpc, install-service, ssh-host, telemetry, google-auth, …)
      hooks/              approval-hook, gh-hook, gh-run: plain TypeScript, no effect import
      codex-run.ts        the adapter between a run's files and `codex app-server` (its own process, uses Effect)
      platform/           Db, Migrations, Events, KeyedLock, Proc, DataDir, ServerConfig, Secrets, Telemetry, Backup
      rpc/                one file per RPC group: handlers only
      http/               plain HTTP routes: health, pairing, webhooks, push answers, static UI, relay, terminal socket
      lifecycle/          rules that span areas: after a task changes, after a run ends, startup recovery
      <area>/             one folder per area; see 06-server.md for the list and each area's services
      prompts/            every prompt the board writes, as text, ported verbatim
    migrations/           named migrations: YYYY-MM-DD-a-few-words.ts
    tests/
      structure/          the structural tests (12-conventions.md)
      e2e/                whole-server tests against a fake agent
  web/                    the board's UI (package huntaway-web)
    src/
      main.tsx, App.tsx
      components/         carried over, a folder per feature, as they are now
      state/              atoms only this app needs (routing, layout, drafts, theme)
      platform/           the browser's side: storage, notifications, service worker, desktop bridge
      index.css
    tests/
      browser/            component checks in a headless Chromium (Vitest browser mode), on a fake board
      ui/                 whole-app checks against a test server (Playwright)
      unit/
  desktop/                the Electron shell (package huntaway-desktop), from apps/web/electron
    src/boot/             the frame: the package's entry, which a release can't replace (plain TypeScript, no effect)
    src/main/             main process: start or attach to the server, windows, shell updates (TypeScript, Effect)
    src/preload/          the bridge the page sees
    src/shared/           the decisions boot and main share, as plain functions
  mobile/                 the phone app (package huntaway-mobile): Expo SDK 58, React Native 0.88, on @huntaway/client (HE-20)
    src/app/              expo-router's screens: the tabs (Inbox, Assistant, Projects, Board), connect, a project, a task
    src/components/       the thread, request cards, composer, Markdown, building blocks
    src/logic/            pure: a board's link, tasks by status, a thread's rows, the Inbox
    src/state/            the registry, the board kept in the keychain, actions
    tests/                the pure logic's (Vitest, Node)
  android/                the apps on Rune, in Rust: the phone's (HE-177), in a Cargo workspace of its own (its README.md)
    crates/a2ui/          huntaway-a2ui: packages/a2ui in Rust, held to it by fixtures that its tests write; no UI
    crates/client/        huntaway-client: the board's RPC, reducers and both apps' pure rules; no UI
    crates/desktop/       huntaway-desktop: the desktop app, drawn by Rune; it starts a server as the Electron one does (HE-179)
    crates/platform/      huntaway-platform: what Rune doesn't draw (web views, dictation), over JNI
    src/                  the screens, drawn with Rune; android/ the Kotlin and resources beside them
packages/
  contracts/              @huntaway/contracts: schemas, errors, RPC groups, HTTP endpoints, events, the thread protocol
  client/                 @huntaway/client: host sessions, atoms, queries and mutations, for the web app
  shared/                 @huntaway/shared: plain functions with no effect import, used by hooks, server and clients
  a2ui/                   @huntaway/a2ui (HE-77): interactive replies, and A2UI's macros ported to TypeScript
  plugin/                 @huntaway/plugin (HE-34): the plugin API, and the example notes plugin (15-plugins.md)
  testing/                @huntaway/testing: fake agent CLIs, fake gh and GitHub, git and board fixtures, test layers
rust/
  shim/                   ia-shim, unchanged
  server/                 huntaway-server: the server again in Rust, beside apps/server (HE-179, 17-rust.md)
skills/                   the board's built-in skills (HE-126, HE-129: agents/BuiltinSkills.ts): learning-guide, learning-quiz
scripts/                  test-server, ui-check, package-server, install scripts, release checks
docs/
  guide/                  the user guide, carried over and corrected as features land
  plan/                   this plan, the spike, and the inventory of the old code
  effect.md               the conventions (12-conventions.md), once M0 lands
```

### What goes in which package

| Package              | Holds                                                                                                                              | May import                              | Must not                                         |
| -------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------- | ------------------------------------------------ |
| `@huntaway/shared`   | Approval-rule matching, the shell-command reader the gh hook uses, task-key and slug helpers, text limits                           | nothing                                 | import `effect` (the hooks load it per tool call) |
| `@huntaway/contracts`| Branded ids, domain structs, tagged errors, the RPC groups, the HTTP endpoints, `BoardEvent`, the thread protocol and its pure reducer | `effect`, `@huntaway/shared`            | Node or DOM APIs; anything that runs at import    |
| `@huntaway/client`   | `HostSession` (one RPC connection), the session directory, board and thread atoms, queries, mutations, optimistic updates           | `effect`, `@effect/atom-react`, contracts, shared | Node, DOM or React Native APIs (the apps provide storage and sockets as layers) |
| `@huntaway/a2ui`     | HE-77: interactive replies. `.`: splitting a reply into Markdown and `<a2ui>` blocks, the message a click sends (imports nothing). `./express`: the board's A2UI catalogs, the rules and check agents get, a thread's surfaces, and A2UI's macros and builder ported from the Python SDK | `@a2ui/agent`, `@a2ui/web_core` | import `effect` or Node modules (plain code the server, the web app and the phone share) |
| `@huntaway/plugin`   | The plugin API (`definePlugin`, `PluginHost`, `pluginTool`, `pluginCall`, `Page`) and the example plugin (15-plugins.md) | `effect`                                | import the board's packages: a plugin depends on it and `effect` alone |
| `@huntaway/testing`  | Fakes and fixtures, including the recorded Claude and Codex sessions                                                                | anything                                | be imported by non-test code                      |

The packages ship their TypeScript sources (`"exports": "./src/index.ts"`), with no build step, as `packages/client`
does today.

## Dependencies

Exact versions go in the pnpm catalog. These are the ones checked by the spike.

### Runtime

| Package                         | Version  | Used by            | For                                                                                   |
| ------------------------------- | -------- | ------------------ | ------------------------------------------------------------------------------------- |
| `effect`                        | 4.1.4    | everything         | Core, `Schema`, `effect/rpc`, `effect/http`, `effect/sql`, `effect/process`, `effect/socket`, `effect/cli`, `effect/ai` (tool schemas), `effect/reactivity` |
| `@effect/platform-node`         | 4.1.3    | server, desktop    | `NodeRuntime`, `NodeHttpServer`, `NodeServices` (file system, path, child processes), `NodeSocket`, `NodeWS` |
| `@effect/sql-sqlite-node`       | 4.1.3    | server             | The SQLite client on Node's built-in `node:sqlite`. No native module                  |
| `@effect/atom-react`            | 4.1.3    | client, web        | Hooks over atoms (`useAtomValue`, `useAtomSet`, `RegistryProvider`)                   |
| `@effect/platform-browser`      | 4.1.3    | web                | `BrowserKeyValueStore` (localStorage behind `Atom.kvs`), `BrowserSocket`, workers     |
| `sharp`                         | ^0.35    | server             | Document images to AVIF, as now                                                       |
| `@dire-kiwi/docs-huntaway`      | 0.6.0    | server             | The docs plugin (HE-42, 15-plugins.md), which brings `@dire-kiwi/docs-render` 0.8.0   |
| `react`, `react-dom`            | ^19.3    | web                | As now                                                                                |
| the web app's other dependencies | as now  | web                | `@xterm/*`, `shiki`, `mermaid`, `react-markdown`, `remark-gfm`, `lucide-react`, `clsx`, `qrcode-generator`, Tailwind 4; `monaco-editor` (HE-137: a guide's code editors, with its own client for language servers) |
| `electron`                      | ^45      | desktop            | As now                                                                                |
| `@a2ui/agent`, `@a2ui/web_core`, `@a2ui/react` | 0.1.0, 0.15.0, 0.15.0 | a2ui, web | HE-77: A2UI Express (parser, prompt generator, renderer state), the catalogs and processor, the React renderer. `zod` 3.25 is their peer |

Leaving: `zustand` (atoms replace the store) and the server's direct dependency on `ws` (it comes with
`@effect/platform-node`). `effect` has no dependencies of its own.

### Development

| Package              | Version                | For                                                                                         |
| -------------------- | ---------------------- | ------------------------------------------------------------------------------------------- |
| `vite-plus`          | 1.5.0                  | `vp check` (Oxfmt, Oxlint, the type check on TypeScript 7), `vp test` (Vitest 5.1), `vp build` |
| `@effect/vitest`     | 4.1.3                  | `it.effect`, `layer(...)`, the test clock                                                   |
| `@effect/tsgo`       | 0.67.7                 | Effect's lint rules inside `vp check` (the `effecttsgo` Oxlint plugin and its `strict` preset) and the editor's language service. Its list of supported Oxlint and tsgolint versions includes Vite+ 1.5.0's |
| `typescript`         | 7.0.2                  | Its `tsc` compiles the server to JavaScript for a release package ([Releases](#releases)); `tsrs` is not needed |
| `playwright`         | 1.64.1                 | `tests/ui` and Vitest's browser mode                                                        |
| `electron-builder`   | ^26                    | Desktop packages                                                                            |

Rust: `ia-shim` keeps its one dependency (`libc`), edition 2024, Rust 1.89+. `huntaway-server` is in the same workspace, on
the same stable toolchain, with the dependencies its `Cargo.toml` lists (axum, tokio, rusqlite, reqwest). `apps/android` is apart from it, with its
own `Cargo.lock` and `rust-toolchain.toml`: Cranelift is a nightly's codegen backend, and the shim stays on stable. It
pins `rune` by revision of its `dev` branch (Rune is pre-release and never rewrites `dev`). The desktop app is a member of
that workspace rather than a folder beside it, so that both apps have one revision of Rune, one lockfile, one build of
it and one CI job; the folder can be renamed if the desktop app goes on.

### On the machine

Node 24 or newer (the server runs from its `.ts` files by type stripping; a release carries its own Node), `git`,
`claude` and/or `codex`, `tmux` for terminals, `gh` for GitHub, `ssh` for SSH links, `python3` for the pty helper
until it is replaced ([06-server.md](06-server.md#terminal)).

## TypeScript settings

One `tsconfig.base.json`, extended by each package:

```jsonc
{
  "compilerOptions": {
    "target": "es2024",
    "module": "nodenext",
    "moduleResolution": "nodenext",
    "strict": true,
    "exactOptionalPropertyTypes": true,
    "noUncheckedIndexedAccess": true,
    "erasableSyntaxOnly": true, // Node runs the sources: no enums, namespaces or parameter properties
    "verbatimModuleSyntax": true,
    "allowImportingTsExtensions": true, // imports name the file: "./Tasks.ts"
    "noEmit": true,
    "skipLibCheck": true
  }
}
```

The old server had `noImplicitAny: false` and `useUnknownInCatchVariables: false`; both are gone. The web app adds
`"jsx": "react-jsx"` and DOM libs; `packages/contracts`, `packages/client` and `packages/shared` have neither DOM nor
Node types, which is how the type check keeps them portable.

## Scripts

| Command             | What it does                                                                                     |
| ------------------- | ------------------------------------------------------------------------------------------------ |
| `pnpm check`        | `effect-tsgo vp check`: format, lint, type check and Effect's diagnostics over the workspace      |
| `pnpm fix`          | The same with fixes applied                                                                      |
| `pnpm typecheck`    | Type check only                                                                                  |
| `pnpm test`         | `vp test`: server, packages, the web app's unit tests and component checks                       |
| `pnpm test:e2e`     | The server's whole-process tests against a fake agent                                            |
| `pnpm test:ui`      | Builds the UI and drives test servers in Chromium                                                |
| `pnpm dev`          | The UI with hot reload against a server (`HUNTAWAY_SERVER`, default the test server last started) |
| `pnpm build`        | The UI, which the server serves                                                                  |
| `pnpm desktop`      | The Electron shell from the checkout                                                             |
| `cargo test`        | The shim's tests                                                                                 |
| `pnpm test:scripts` | The install scripts' tests, on fakes in a temp folder (`scripts/install*-test.sh`)               |

Formatting stays Oxfmt at 160 columns. Linting is Oxlint with type-aware rules plus `@effect/tsgo`'s strict preset,
with every rule at error and warnings failing the check: [12-conventions.md](12-conventions.md#linting) has the
configuration, which was run in [the spike](spike/lint/README.md). Markdown under `docs/` is wrapped at 120.

## CI

`.github/workflows/test.yml`, with the same shape as the old one because the same things make it fast: a `tree` job
that skips the rest when exactly these files have already passed, then `check`, `server`, `packages`, `web`,
`ui (1/3 to 3/3)`, `e2e` (against `apps/server`, then against the Rust server) and `rust` in parallel, then `green` to record the pass. Self-hosted runners for
the owner's branches. `.github/workflows/release.yml` builds a release ([Releases](#releases)).

The server's browser tests (`apps/server/src/browser`) use the runner image's Chromium (`CHROMIUM=/usr/bin/chromium`
in the `test` job, which fails if it's missing rather than skipping them). The job starts it once before `pnpm test`:
a runner's disk is read in from its image on first use, and the first start of Chromium in the middle of the tests,
with every CPU busy, took longer than the 20 s the server gives Chrome to answer (HE-73). On an idle runner the first
start took 3 s on one and 49 s on another, and 0.5 s once it had been read.

## Releases<a id="releases"></a>

As the old repository makes them (task 8.5), less the phone app. Publishing a GitHub release whose tag is its version
(`v1.2.3`, semver) runs `release.yml`; running it by hand with a tag builds that release again and replaces its files.
For Linux x64 and macOS arm64 it:

1. `scripts/package-server.sh release-server`: the server for the desktop app's resources and for hosts, a folder
   that runs on its own. `huntaway` (the launcher), `build.json` (`{ "version", "commit" }`, what the server reports),
   `ia-shim` (`cargo build --release`), `ui/` (`pnpm build`), `skills/` (the built-in skills, HE-129), `node/bin/node` (the Node the job runs on, copied as
   the old script did, never a version manager's shim), and `server/`: `src/` and `migrations/` compiled to `.js`
   without tests, `package.json`, and the production `node_modules` from `pnpm deploy --prod` (hoisted, copied so
   that nothing is a symbolic or hard link). `@huntaway/shared` and `@huntaway/contracts` ship TypeScript, which Node
   will not strip under `node_modules`, so they are compiled too and their `exports` point at the `.js`. What Node
   never loads is left out: `.ts`/`.d.ts` files and source maps under `node_modules`, `@types`.
   The compiler is TypeScript 7's own `tsc` (the workspace's `typescript`), with `rewriteRelativeImportExtensions`;
   it type-checks the server as it compiles it, so a type error fails the package. Beside the folder go
   `huntaway-server-<v>-<os>-<arch>.tar.gz`, one top folder of that name, and its `.sha256`; the script checks the
   tarball as installing a release does (one top folder, no absolute or `..` entries, only files and folders,
   `huntaway`, `ia-shim` and `ui/index.html` in it, and the built-in skills' `SKILL.md`s) and that
   `huntaway --version` says `huntaway <v>`.
2. `scripts/release-check.sh release-server <v>`: the package starts on 127.0.0.1 on a free port with a fresh data
   folder and no agents, `/api/health` reports the version and `build.json`'s commit, `/` serves the UI, and the
   approval hook answers through the packaged launcher; then it is stopped by its PID.
3. `pnpm --filter huntaway-desktop run dist`: the desktop packages, into `apps/desktop/release/`, whose resources'
   server is checked as the old workflow did.
4. The server tarball for hosts: `scripts/package-server.sh` again into `release/`, with `HUNTAWAY_SHELL_DIR` set
   to the built desktop shell, which adds `electron/` (its `*.cjs` and `shell.json` `{ electron, boot: 1 }`).
5. On Linux, `huntaway-<v>-release.json` `{ version, shell, electron }`, `shell` printed by apps/desktop's `stamp`
   script.

The `attach` job, the only one with `contents: write`, uploads every file to the release; GitHub's own sha256 digest
of each asset is what `Releases` and `scripts/install-release-host.sh` check. Nothing needs a secret.

To try a change to the packaging before a release ships it, run the first two steps in a checkout (`VERSION=x.y.z`
to stamp another version), and `pnpm test:scripts` for the install scripts. Measured on the reference machine (HE-6,
Node 26.8.1, ia-shim already built): the package took 8 s (the type-checking compile under 1 s); 173 MB unpacked,
of which `node/` 144 MB and `server/` 25 MB (`effect` most of it); the tarball 53 MB. The approval hook through the
packaged launcher: 36 ms with an empty compile cache, 23–30 ms after (from a checkout: 61, then 24–29).

**Installing.** `scripts/install-release-host.sh` installs a host from a release's tarball (checked against GitHub's
digest, unpacked into `~/.local/share/huntaway-effect-server/<v>/`, `current` pointed at it) and prints the
`install-service`, `serve` and SSH forced-command lines with `HUNTAWAY_RELEASE_UPDATES` set, on
`~/.local/share/huntaway-effect` and port 7879 unless told otherwise; it installs no service itself.
`scripts/install.sh` installs the desktop app from source into `~/.local/share/huntaway-effect-app`, with a launcher
`huntaway-effect-desktop` and a `huntaway-effect.desktop` entry ("Huntaway Effect.app" on macOS), so that it sits
beside the old app until the switch. The release's desktop packages are named for that too (HE-12,
`apps/desktop/scripts/dist.ts`): the Arch package is `huntaway-effect` in `/opt/Huntaway Effect` with
`/usr/bin/huntaway-effect-desktop` and a `huntaway-effect-desktop.desktop` entry, and the Mac app "Huntaway Effect.app"
(bundle id `nz.net.ivan.huntaway-effect`), so `pacman -U` installs it beside the old `huntaway` package rather than over
it; the release files keep the names `huntaway-<v>-…` the updaters look for. Their tests run them on fakes (`curl`, `systemctl`, `loginctl` on PATH, a HOME
of their own) and never touch the machine.

**Pull request previews** are not in this repository, as they were not in the old one: the old previews were
deployed from a private repository (huntaway-deploy) that holds the hosts and domains, and are paused there. A
preview is a release package (or a checkout) started with `serve --demo --open-token`, so any browser that opens it
is signed in ([05-protocol.md](05-protocol.md)); bringing them back is a change in that repository, which builds from
`scripts/package-server.sh`.

## Names that stay, and names that change

Some names are baked into things that outlive a server or live outside this repository. They stay:

- `ia-shim`, and every file name in a run's folder.
- The branch prefix `ia/` and the refs under `refs/huntaway/` (existing branches, worktree folders and CI rules use
  them).
- The variables given to a project's setup, teardown and status scripts (`IA_TASK_KEY`, `IA_WORKTREE_PATH`…), which
  users' scripts read. Each is also set as `HUNTAWAY_…`.
- `HUNTAWAY_TASK_ID` in an agent's environment.
- The board's MCP server name `huntaway`, and tool names as they are (agents' prompts, approval rules and old
  threads name them).

The data folder is new: `~/.local/share/huntaway-effect`, with a default port of 7879, so the new server runs beside
the old board on one machine until the switch ([11-migration.md](11-migration.md#a-data-folder-of-its-own)).

The phone app (`apps/mobile`, HE-20) is built on `packages/client`, which stays free of DOM, Node and React Native APIs:
the app gives it the board's URL and token and React Native's global `WebSocket`, as the browser does
([09-frontend.md](09-frontend.md#the-phone-app)). Its own pins are Expo's (`react` 19.3.0, where the web app has 19.3.1:
React Native's renderer needs its exact React), so they are in its `package.json`, not the catalog.

Everything else takes the product's name: the server's own environment variables become `HUNTAWAY_*` (`IA_PORT` is
`HUNTAWAY_PORT`), the test scripts' variables too, and the `issue-agent` command, `issue_agent` MCP server name and
`IA_*` server variables are not carried. [14-dropped-and-open.md](14-dropped-and-open.md) lists this with the
other things left behind.
