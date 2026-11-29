# The formats huntaway-store reads and writes

Every file the TypeScript server (`apps/server`) and ia-shim (`rust/shim`) keep in the data folder, and every table of
`board.db`, with what writes it and how far this crate covers it. **Covered** means a reader and a writer here that are
byte-compatible with the TypeScript (same layout, JSON key order and format, permissions) and tested; **schema** means
the table is made exactly as the TypeScript makes it, but there is no typed row for it yet; **path** means
[`DataDir`](src/datadir/mod.rs) names it but nothing here reads or writes its contents; **no** means not yet.

Paths are relative to the data folder (`--data-dir`, else `$XDG_DATA_HOME/huntaway-effect`, else
`~/.local/share/huntaway-effect`), which is made 0700 and resolved through symbolic links (`DataDir::open`). Files are
made with the default mode (0666 less the umask) unless a mode is given.

## How it is checked

- `tests/schema.rs`: a fresh database migrated here has, line for line, the schema of one the TypeScript server
  migrated (`tests/fixtures/ts-schema.sql`, made by `scripts/dump-ts-schema.sh` from `scripts/test-server.sh --seed`,
  normalized by `tests/fixtures/normalize.sql`: `sqlite_master` sorted, the file's pragmas, the migrations' names).
  A TypeScript-made demo board (`tests/fixtures/ts-demo.db`, from `test-server.sh --demo`) opens here with nothing to
  migrate, and the file is byte for byte the same after; with its last migration taken away it is backed up and
  migrated back to the same schema.
- `tests/rows.rs`: the demo board's profiles, projects, tasks, pens and settings read as typed rows and write back
  byte for byte; rows written here (every JSON column of a task set) read back equal.
- `scripts/check-ts-reads-rust.sh` (not part of `cargo test`; needs node): the TypeScript server, restarted on a data
  folder whose `board.db` this crate made and filled (`examples/make-board.rs`), runs no migration and returns the
  rows as written from `tasks.get`, `profiles.list`, `projects.get`, `pens.list` and `host.settings`. Last run: passed;
  its start's own sweeps changed `tasks.restack`, `tasks.servers`, `tasks.updated_at` and `projects.repo_root`, which
  is the server's behaviour, not a reading of them.
- The unit tests of `datadir` compare the files written with the TypeScript's text, byte for byte.

Run `scripts/dump-ts-schema.sh` and commit the fixtures again whenever `apps/server/migrations` changes; then port the
new migration (`src/migrations`): `every_typescript_migration_is_here_by_name` fails until it is.

## board.db

Opened as `platform/Db.ts` opens it ([`db::open`](src/db.rs)): `busy_timeout = 5000`, `journal_mode = WAL` (retried
while busy), `foreign_keys = ON`, `synchronous = NORMAL`, `journal_size_limit = 33554432`; double-quoted strings
refused and extensions off, as `node:sqlite` has them; `board.db`, `-wal` and `-shm` chmod 0600. Page size 4096,
`auto_vacuum` 0, UTF-8, `user_version` 0.

| What | Written by (TypeScript) | Here |
| --- | --- | --- |
| The schema: 21 migrations, `2026-11-12-initial` to `2026-12-03-learning-guide` | `apps/server/migrations/*.ts`, run by `platform/Migrations.ts` | **Covered**: `migrations::MIGRATIONS`, `run_migrations` (each in `BEGIN IMMEDIATE` with its record; newer builds' names left alone; `after` checked; `foreign_keys: false` with `foreign_key_check`) |
| `migrations(name, applied_at)` | `Migrations.ts` | **Covered**: `rows::migration`, `migrations::applied`. `applied_at` is `2026-11-29T09:28:45.974Z` |
| `profiles` | `ProfileRepo` (and `AgentConfigRepo`, `ApprovalRulesRepo`) | **Covered**: `rows::profile` (every column, `asana_token` and `approval_rules` too) |
| `projects` | `ProjectRepo` | **Covered**: `rows::project` |
| `tasks` | `TaskRepo` (and `ContextStatsRepo`, `StackTitleRepo`, `LearningRepo`…) | **Covered**: `rows::task::TaskRow`, every column; JSON columns typed (`rows::json`) and keeping unknown fields; `key`, `queued_message` as the wire works them out |
| `task_queue`, `task_steers` | `TaskRepo` | **Covered**: `rows::task::{queued, enqueue, steers, add_steer}` |
| `pens` | `PenRepo` | **Covered**: `rows::pen` (with `task_count`; an unknown colour reads `blue`) |
| `settings(key, value)`: host settings, `experiment_<id>`, `settings_sync*`, `desktop_tools`, `spaces_tools`, `speech_model`, `telemetry_*` | `SettingsRepo`, `HostSettings`, `TelemetryRepo`, `SettingsSync` | **Covered** for `SettingsRepo`'s get/set/all and `HostSettings` (`rows::settings`); the other keys as text |
| Secrets in `settings` (`vapid_key`, `telemetry_password`) | `platform/Secrets.ts` | **Covered**: `settings::secret`, `secret_or_make` |
| `agent_configs` | `AgentConfigRepo` | schema |
| `agent_mcp_servers`, `agent_skills`, `agent_tool_switches`, `project_agent_tools`, `skill_sources` | `AgentToolsRepo` | schema |
| `approval_log` | `ApprovalRulesRepo` | schema |
| `automations`, `automation_runs` | `AutomationRepo`, `RunRepo` | schema |
| `call_usage` | `SideCalls` | schema |
| `checkpoints` | `CheckpointRepo` | schema |
| `context_stats` | `ContextStatsRepo` | schema |
| `counters` (`thread_write`) | `ThreadStore` | schema |
| `threads`, `thread_items`, `thread_requests`, `thread_events` | `ThreadStore` | schema |
| `thread_tools` | `ReviewRepo`, `WorkflowStore` | schema |
| `runs`, `run_grants` | `RunRepo` | schema |
| `permission_requests` | `PermissionRepo` | schema |
| `mcp_calls` | `McpCallRepo` | schema |
| `desktop_ops` | `DesktopOpRepo` | schema |
| `device_tokens` | `DeviceRepo` | schema |
| `documents` | `TaskDocumentRepo` | schema |
| `docs`, `doc_versions`, `doc_pages`, `doc_labels`, `doc_images`, `doc_version_images`, `doc_comments`, `docs_site_clients`, `docs_site_connections`, `docs_site_published` | none now: the docs plugin copies them to `plugins/docs/plugin.db` (its migration `0002`) | schema |
| `learning_subjects`, `learning_objectives`, `learning_questions`, `learning_prepared`, `learning_guide_pages`, `learning_guide_comments` | `LearningRepo`, `GuideRepo` | schema |
| `links` | `LinkRepo` | schema |
| `pr_states`, `pr_watches` | `PrWatchRepo` | schema |
| `profile_former_names` | `ProfileRepo` | schema; `profile::insert`/`update` delete the name taken, as the TypeScript's do |
| `push_subscriptions`, `push_answer_tokens` | `PushRepo` | schema |
| `review_stats` | `ReviewRepo` | schema |
| `setting_versions` | `SettingsSyncRepo` | schema |
| `sign_ins` | `SignInRepo` | schema |
| `space_teleports` | `TeleportRepo` | schema |
| `telemetry_outbox` | `TelemetryRepo` | schema |
| `token_usage` | `TokenRepo` | schema |
| `workflows`, `workflow_runs` | `WorkflowStore` | schema |

## The data folder

| Path | Written by | Format | Here |
| --- | --- | --- | --- |
| `board.db` (`-wal`, `-shm`) | `Db.ts` | SQLite, 0600 | **Covered** (above) |
| `backups/board-<from>-to-<to>-<YYYY-MM-DDTHH-MM-SS>Z.db` | `Backup.ts`, before migrating a database that has migrations recorded | `VACUUM INTO`, 0600, folder 0700; names with `[^A-Za-z0-9.-]` made `_`; the newest 2 kept | **Covered**: `backup::before_migrate`, `prune` (refuses to go on unless `skip_db_backup`, with the TypeScript's message) |
| `host_id`, `auth_token`, `hub_token` | `Identity.ts` (`auth_token` only without `--token`) | 64 lowercase hex and `\n`, 0600; read trimmed, made again when empty | **Covered**: `datadir::identity::Identity::load`, `load_or_make`, `new_token` |
| (the run secret, not a file) | `Identity.runSecret` | `HMAC-SHA256(token, "mcp:" + run id)`, hex | **Covered**: `identity::run_secret`, `Identity::is_run_secret` |
| `import.json` | `huntaway import-legacy` | compact JSON and `\n`, 0600: `from, at, old_host_id, rehearsal, database` | **Covered**: `datadir::files::{import_record, write_import_record}` |
| `import-report.json`, `legacy-copy.db`, `board.db.partial`, `replaced-<time>/` | `import-legacy` | JSON / SQLite / folder | no |
| `attachments/<id>/<name>` | `tasks/Attachments.ts` | the file's bytes; `<id>` 32 hex (a UUID v4 without dashes), `<name>` cleaned; no sidecar | **Covered**: `datadir::attachments::{save, read, clean_name, mime, ids_in}`; the pruner (unreferenced for 7 days) is not |
| `runs/<run id>/` | `runs/RunDir.ts` and ia-shim | below | **Covered** (below) |
| `projects/<id>/scratch/`, `worktrees/`, `agent/.claude/skills/`, `agent-threads/<thread>/` | `Projects`, `Worktrees`, `AgentTools` | folders; skills copied with their modes | path (`DataDir::project_dir`) |
| `profiles/<id>/scratch/`, `agent/`, `agent-threads/<thread>/` | `Profiles`, `AgentTools` | folders | path (`DataDir::profile_dir`) |
| `documents/<task>/` (`plan.html`, `artifact.html`, `diagram.mmd`, `guide/*.md`, `edits/…`) | the agent; `learning/GuideFiles.ts` | the agent's files | path (`DataDir::documents`) |
| `assistants/<task>/` (`USER.md`, `MEMORY.md`, `.gitignore`, `memory/`, `brief.html`, `brief.json`), `assistants/<task>.git/` | `assistant/memory/workspace.ts`, the agent | text, a git repository | path (`DataDir::assistant`) |
| `plugins/<id>/plugin.db`, `plugins/<id>/files/` | `plugins/start.ts`; the plugin's own migrations (docs: `@dire-kiwi/docs-huntaway`'s `dist/schema.js`) | SQLite (0600, its own `migrations` and `huntaway_secrets` tables), folders 0700 | path (`DataDir::plugin`, `plugin_database`); the plugin databases' schemas are not ported |
| `skill-sources/<id>/` | `AgentTools` (`git clone`) | git checkouts | path |
| `ssh/id_ed25519`, `ssh/id_ed25519.pub`, `ssh/known_hosts` | `hosts/Ssh.ts` (`ssh-keygen`, ssh) | OpenSSH, folder 0700 | path (`DataDir::ssh`) |
| `app/<version>/`, `app/<version>.partial/` | `update/Releases.ts` | release tarballs | path (`DataDir::app`) |
| `app/state.json` | `update/releases/appDir.ts`, and the desktop app | compact JSON and `\n` through `state.json.<pid>.tmp`: `current, previous, staged, trying, bad`, then other keys sorted | **Covered**: `datadir::files::{installed, write_installed}` |
| `tmux.sock` | tmux, `-S <data dir>/tmux.sock` | socket | path (`DataDir::tmux_socket`) |
| `gh-shim/gh` | `github/Gh.ts` | `#!/bin/sh` script, 0755 | no |
| `incoming.bundle`, `outgoing.bundle` | `update/Updater.ts` | git bundles, removed after use | no |
| `cua-driver/<version>/`, `browser/profile/`, `browser/chrome/<version>/`, `speech/models/*.gguf`, `demo/README.md` | `desktop/`, `browser/`, `speech/`, `lifecycle/Demo.ts` | downloads, Chrome's profile, models | no |

### A run's folder, `runs/<run id>/`

The contract between the server and ia-shim ([`datadir::run::RunFolder`](src/datadir/run.rs); `RUN_FORMAT` 6, the
oldest followed 5). ia-shim reads only `prompt`, `input.jsonl` and whether `input.closed` is there.

| File | Written by | Format | Here |
| --- | --- | --- | --- |
| `run.json` | server, first | `{"boot":<boot id or null>,"format":6,"version":"…"}`; missing or odd format is 1 | **Covered**: `write_header`, `header`, `RunHeader::format`, `format_support`, `rebooted`, `boot_id` |
| `prompt` | server | the prompt, or a stream-json line and `\n` | **Covered**: `write_prompt` (the line's content is the agent drivers') |
| `input.jsonl` | server (made empty, then one append a line: trimmed and `\n`) | stream-json lines | **Covered**: `create_input`, `append_input` (refused once `input.closed` or `exit`), `input` |
| `input.closed` | server | empty | **Covered**: `close_input`, `input_closed` |
| `awaited` | server | the prompt id, no newline; read trimmed | **Covered**: `awaited`, `set_awaited` |
| `mcp-run.json` | server | compact: `cwd, github_account, review, in_process, desktop`, then `spaces`, `browser`, `learning` only when true; read leniently | **Covered**: `write_mcp_run`, `mcp_run` |
| `mcp.json` | server | `{"mcpServers": …}`, keys sorted all the way down, two-space JSON; holds the run's bearer secret | **Covered**: `write_mcp_config` (what goes in it is the agent drivers') |
| `system-prompt.md` | server | text | **Covered**: `write_system_prompt` |
| `codex.json`, `acp.json` | server | two-space JSON of `CodexSpec` / `AcpSpec`; their being there marks a Codex or ACP run | written as given (`Launch::codex`, `acp`), `is_codex`, `is_acp`; the specs' schemas are not typed here |
| `spec.json` | server, last | two-space JSON `{"args":[…],"config_dir":…,"cwd":"…"}` | **Covered**: `write_spec`, `spec`; `prepare` writes all of the above in the TypeScript's order |
| `shim.pid`, `pid` | ia-shim, through `.<name>.tmp` | decimal, no newline; read trimmed, `[+-]digits`, 32-bit | **Covered**: `pids`, `parse_pid` |
| `out.jsonl`, `err.log` | ia-shim (the agent's stdout and stderr, appended) | JSON lines / text | **Covered**: `read_output` (whole lines from an offset, `\r\n` as `\n`, chunks doubled for long lines), `error_tail` (last 4000 bytes) |
| `exit` | ia-shim through `.exit.tmp`; the server for a vanished shim | `{"code":N\|null,"signal":N\|null[,"error":"…"]}`; read leniently | **Covered**: `exit`, `write_exit` |
| `reap`, `orphan` | server | empty markers | **Covered**: `marker`, `set_marker` |
| `background` | server, through `.background.tmp` | JSON list of `{id,type,description,since[,command][,tool]}` and `\n`; removed when empty | **Covered**: `write_background`, `background` |
| `background-killed`, `background-detached` | server, through a temp file | compact JSON list, as above | **Covered**: `write_background_list`, `background` |
| `background-ended` | server, through a temp file | `{"ended":[…],"taken":[…]}` | **Covered**: `background_ended`, `write_background_ended` |
| `background-calls` | server, through a temp file | `{"<tool use id>":{"tool":…,"command":…}}` | **Covered**: `background_calls`, `write_background_calls` |
| `background-waited` | server (a plain write) | compact JSON list of ids | **Covered**: `background_waited`, `set_background_waited` |

## Not in the data folder

The task temp folders (`$TMPDIR/ha-<hash>/<task>/`), the launcher's restart folder (`$TMPDIR/huntaway-serve.*`), the
per-account gh configs (`<cache>/huntaway/gh-account/`), the systemd unit and the agents' own config folders are not
the data folder's, and not covered here.

## Known differences

- JSON written here follows `JSON.stringify` (compact or two spaces, the same escapes), but a float that is a whole
  number is written `1.0` where JavaScript writes `1`. No column or file this crate writes holds one but
  `tasks.position`, `cost_usd` and `pens.position`, which are REAL columns, not JSON.
- `sort_keys` sorts by UTF-16 code units, as JavaScript does.
- When a migration fails, the TypeScript server dies; here `run_migrations` returns the error (with `foreign_keys` back
  on).
