PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT;
INSERT INTO migrations VALUES('2026-11-12-initial','2026-11-29T09:29:04.021Z');
INSERT INTO migrations VALUES('2026-11-13-permission-request-runs','2026-11-29T09:29:04.053Z');
INSERT INTO migrations VALUES('2026-11-15-message-hops','2026-11-29T09:29:04.070Z');
INSERT INTO migrations VALUES('2026-11-16-link-mesh','2026-11-29T09:29:04.079Z');
INSERT INTO migrations VALUES('2026-11-16-profile-former-names','2026-11-29T09:29:04.082Z');
INSERT INTO migrations VALUES('2026-11-16-sign-ins','2026-11-29T09:29:04.084Z');
INSERT INTO migrations VALUES('2026-11-16-space-teleports','2026-11-29T09:29:04.086Z');
INSERT INTO migrations VALUES('2026-11-19-model-fallback','2026-11-29T09:29:04.088Z');
INSERT INTO migrations VALUES('2026-11-20-review-unread','2026-11-29T09:29:04.090Z');
INSERT INTO migrations VALUES('2026-11-21-acp-command','2026-11-29T09:29:04.092Z');
INSERT INTO migrations VALUES('2026-11-24-output-style','2026-11-29T09:29:04.094Z');
INSERT INTO migrations VALUES('2026-11-26-code-mode','2026-11-29T09:29:04.096Z');
INSERT INTO migrations VALUES('2026-11-26-default-output-style','2026-11-29T09:29:04.099Z');
INSERT INTO migrations VALUES('2026-11-27-task-sets','2026-11-29T09:29:04.101Z');
INSERT INTO migrations VALUES('2026-11-28-run-grants','2026-11-29T09:29:04.103Z');
INSERT INTO migrations VALUES('2026-11-29-learning','2026-11-29T09:29:04.105Z');
INSERT INTO migrations VALUES('2026-11-30-learning-summary','2026-11-29T09:29:04.107Z');
INSERT INTO migrations VALUES('2026-12-01-learning-without-project','2026-11-29T09:29:04.111Z');
INSERT INTO migrations VALUES('2026-12-02-learning-build-model','2026-11-29T09:29:04.113Z');
INSERT INTO migrations VALUES('2026-12-02-learning-prepared','2026-11-29T09:29:04.114Z');
INSERT INTO migrations VALUES('2026-12-03-learning-guide','2026-11-29T09:29:04.118Z');
CREATE TABLE profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    default_model TEXT,
    created_at TEXT NOT NULL,
    claude_config_ids TEXT NOT NULL DEFAULT '[]',
    agent_access TEXT NOT NULL DEFAULT '[]',
    github_account TEXT,
    clone_dir TEXT,
    asana_token TEXT,
    asana_user TEXT,
    asana_enabled INTEGER NOT NULL DEFAULT 1,
    limit_wait INTEGER NOT NULL DEFAULT 0,
    limit_switch INTEGER NOT NULL DEFAULT 0,
    reviewers TEXT,
    summarizers TEXT,
    merge_approval INTEGER NOT NULL DEFAULT 0,
    require_pr_approval INTEGER NOT NULL DEFAULT 0,
    assistant_host TEXT,
    assistant_config_id TEXT,
    threads_config_id TEXT,
    telemetry INTEGER NOT NULL DEFAULT 0,
    telemetry_titles INTEGER NOT NULL DEFAULT 1,
    tint TEXT,
    approval_rules TEXT
  , default_output_style TEXT) STRICT;
INSERT INTO profiles VALUES('6fda2b30-bbda-47a3-82db-49a567645ce7','Default',NULL,'2026-11-29T09:29:04.435Z','["7d47f51b-87f3-4019-b49b-a6f2d25bd616"]','[]',NULL,NULL,NULL,NULL,1,0,0,NULL,NULL,0,0,NULL,NULL,NULL,0,1,NULL,NULL,NULL);
CREATE TABLE agent_configs (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    config_dir TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    agent TEXT NOT NULL DEFAULT 'claude',
    show_usage INTEGER NOT NULL DEFAULT 0,
    restart_window INTEGER NOT NULL DEFAULT 0,
    api_url TEXT,
    api_key TEXT,
    management_key TEXT
  , command TEXT) STRICT;
INSERT INTO agent_configs VALUES('7d47f51b-87f3-4019-b49b-a6f2d25bd616','Default','~/.claude','2026-11-29T09:29:04.434Z','claude',0,0,NULL,NULL,NULL,NULL);
CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    key TEXT NOT NULL,
    repo_path TEXT NOT NULL,
    scratch_path TEXT NOT NULL,
    worktrees_root TEXT NOT NULL,
    base_branch TEXT,
    setup_script TEXT NOT NULL DEFAULT '',
    teardown_script TEXT NOT NULL DEFAULT '',
    use_worktrees INTEGER NOT NULL DEFAULT 1,
    permission_mode TEXT,
    model TEXT,
    next_number INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    auto_review INTEGER NOT NULL DEFAULT 1,
    review_rounds INTEGER NOT NULL DEFAULT 2,
    claude_config_ids TEXT,
    start_prompt TEXT,
    review_prompt TEXT,
    merge_prompt TEXT,
    reviewers TEXT,
    group_name TEXT,
    status_script TEXT NOT NULL DEFAULT '',
    status_scripts TEXT NOT NULL DEFAULT '{}',
    former_keys TEXT NOT NULL DEFAULT '[]',
    repo_root TEXT,
    archived_at TEXT,
    github_account TEXT,
    done_when_merged INTEGER NOT NULL DEFAULT 1,
    watch_pull_requests TEXT NOT NULL DEFAULT 'off',
    setup_task_id TEXT,
    pr_preview_url TEXT,
    copy_files TEXT NOT NULL DEFAULT '',
    link_folders TEXT NOT NULL DEFAULT '',
    auto_summary INTEGER NOT NULL DEFAULT 1,
    summarizers TEXT,
    pull_requests INTEGER NOT NULL DEFAULT 1,
    merge_approval INTEGER,
    require_pr_approval INTEGER,
    use_workflows INTEGER NOT NULL DEFAULT 0,
    is_git INTEGER NOT NULL DEFAULT 0,
    has_commits INTEGER NOT NULL DEFAULT 0
  , output_style TEXT) STRICT;
INSERT INTO projects VALUES('715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','6fda2b30-bbda-47a3-82db-49a567645ce7','Demo','DEMO','/tmp/ha-6920198a/8d5dc0aa61df/huntaway-test-8DOLL3/demo','/tmp/ha-6920198a/8d5dc0aa61df/huntaway-test-8DOLL3/projects/715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb/scratch','/tmp/ha-6920198a/8d5dc0aa61df/huntaway-test-8DOLL3/projects/715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb/worktrees',NULL,'','',0,NULL,NULL,12,'2026-11-29T09:29:04.514Z',1,2,NULL,NULL,NULL,NULL,NULL,NULL,'','{}','[]','',NULL,NULL,1,'failures',NULL,NULL,'','',1,NULL,1,NULL,NULL,0,0,0,NULL);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    kind TEXT NOT NULL DEFAULT 'task',
    parent_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    group_name TEXT,
    created_by TEXT,
    task_type TEXT,
    labels TEXT NOT NULL DEFAULT '[]',
    work_dir TEXT,
    document_at TEXT,
    number INTEGER NOT NULL DEFAULT 0,
    pen_id TEXT,
    fanout_id TEXT,
    position REAL NOT NULL DEFAULT 0,

    title TEXT NOT NULL,
    title_pinned INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'todo',
    resolution TEXT,
    done_at TEXT,
    attention_reason TEXT,
    starred INTEGER NOT NULL DEFAULT 0,
    remind_at TEXT,
    reminder TEXT,
    preview_url TEXT,
    pr_url TEXT,
    pr_checks TEXT,
    external_links TEXT,
    todos TEXT,
    tracked TEXT,
    context TEXT,
    context_detail TEXT,
    cost_usd REAL NOT NULL DEFAULT 0,
    last_activity_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,

    use_worktree INTEGER NOT NULL DEFAULT 0,
    worktree_path TEXT,
    branch TEXT,
    base_branch TEXT,
    worktree_state TEXT NOT NULL DEFAULT 'none',
    worktree_error TEXT,
    start_from TEXT,
    merges_into TEXT,
    carries TEXT,
    restack TEXT,
    github_stack INTEGER,
    stack_title TEXT,
    stack_description TEXT,
    stack_pinned INTEGER NOT NULL DEFAULT 0,
    stack_input TEXT,
    stack_run TEXT,
    merging INTEGER NOT NULL DEFAULT 0,
    remerge INTEGER NOT NULL DEFAULT 0,
    merge_approval TEXT,
    depends_on TEXT NOT NULL DEFAULT '[]',
    waiting INTEGER NOT NULL DEFAULT 0,

    session_id TEXT,
    running INTEGER NOT NULL DEFAULT 0,
    run_started_at TEXT,
    limit_reset_at TEXT,
    agent_wait TEXT,
    background_work TEXT,
    servers TEXT,
    lost_background TEXT,
    steerable INTEGER NOT NULL DEFAULT 0,
    model TEXT,
    effort TEXT,
    permission_mode TEXT,
    claude_config_id TEXT,
    auto_allow TEXT NOT NULL DEFAULT '[]',
    review TEXT,
    summaries TEXT NOT NULL DEFAULT '[]',
    rewind TEXT
  , model_fallback TEXT, review_unread INTEGER NOT NULL DEFAULT 0, output_style TEXT, lead_id TEXT, set_branch TEXT, learning_subject_id TEXT) STRICT;
INSERT INTO tasks VALUES('2608a5c4-fd8d-4dc9-9264-d58d19bb71e9','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,1,NULL,NULL,1,'Try dragging this card to another column',0,'Cards can be dragged between columns and reordered within one.','todo',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.516Z','2026-11-29T09:29:04.516Z','2026-11-29T09:29:04.516Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('4edc34de-781e-4115-9bbd-6dbb711f0803','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,2,NULL,NULL,2,'Edit this task''s title and description',0,'Open the card and change it. Everything here is scratch data.','todo',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.524Z','2026-11-29T09:29:04.524Z','2026-11-29T09:29:04.524Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('51608364-2901-402c-9ada-697866346549','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,3,NULL,NULL,1,'Something being worked on',0,'A task with an agent at work sits here.','in_progress',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]','[{"text":"Read how the board stores tasks","status":"completed"},{"text":"Add the new column and its migration","status":"completed"},{"text":"Show it on the task''s card","status":"in_progress"},{"text":"Push it to clients as it changes","status":"pending"},{"text":"Add it to the demo board","status":"pending"},{"text":"Write the tests","status":"pending"},{"text":"Open a pull request","status":"pending"}]',NULL,NULL,NULL,0,'2026-11-29T09:29:04.527Z','2026-11-29T09:29:04.527Z','2026-11-29T09:29:04.543Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('0833f3f6-615f-41b3-8913-4d401736e4a2','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,4,NULL,NULL,1,'A task waiting on an answer',0,'The agent asked a question and the task needs attention.','needs_attention',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.530Z','2026-11-29T09:29:04.530Z','2026-11-29T09:29:04.530Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('fc54f423-3a9b-4a78-9898-1bd8520e500d','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,5,NULL,NULL,1,'Finished work to look over',0,'The agent is done and the change is ready for review.','in_review',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.534Z','2026-11-29T09:29:04.534Z','2026-11-29T09:29:04.534Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('85e853d7-e4fe-4f96-a2a4-42f680b8aa30','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,6,NULL,NULL,1,'Merged and closed',0,'','done','done','2026-11-29T09:29:04.536Z',NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.536Z','2026-11-29T09:29:04.536Z','2026-11-29T09:29:04.536Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('5d3699fc-2009-4ef9-8b78-3795b71f1735','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,7,NULL,NULL,1,'An idea for later',0,'Backlog items come first on the board, in a column that starts collapsed.','backlog',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.539Z','2026-11-29T09:29:04.539Z','2026-11-29T09:29:04.539Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('926d2b69-e096-43e4-a262-b94c2ca80b3f','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'[]',NULL,NULL,8,NULL,NULL,2,'Shipped last week',0,'Tasks done for two days are archived: they leave the board for the list view''s Archived section.','done','done','2026-11-22T09:29:04.555Z',NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.550Z','2026-11-29T09:29:04.550Z','2026-11-29T09:29:04.555Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('a4f86a61-c0a5-49b5-956c-586349610aab','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'["diagram"]',NULL,'2026-11-29T09:29:04.575Z',9,NULL,NULL,2,'How a task moves across the board',0,'Draw the columns a task goes through and what moves it between them.','in_review',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.558Z','2026-11-29T09:29:04.558Z','2026-11-29T09:29:04.575Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('d5c781d8-93b6-4d88-a61b-b56efc961776','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'["plan"]',NULL,'2026-11-29T09:29:04.586Z',10,NULL,NULL,3,'Plan a dark mode for the demo site',0,'Plan how to add a dark mode that follows the system setting, with a toggle to override it.','in_review',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.577Z','2026-11-29T09:29:04.577Z','2026-11-29T09:29:04.586Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('cd0dee53-cc08-4bc0-bc98-602791fd34b3','6fda2b30-bbda-47a3-82db-49a567645ce7','715ed8d9-a1f6-4e56-b3cf-f1bc36f286bb','task',NULL,NULL,NULL,NULL,'["artifact"]',NULL,'2026-11-29T09:29:04.599Z',11,NULL,NULL,4,'A release notes card',0,'Make a small card announcing this release''s three main changes.','in_review',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.588Z','2026-11-29T09:29:04.588Z','2026-11-29T09:29:04.599Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
INSERT INTO tasks VALUES('bad46bd6-bef8-4397-860a-d333993bc443','6fda2b30-bbda-47a3-82db-49a567645ce7',NULL,'task',NULL,NULL,NULL,'scratch','[]',NULL,NULL,1,NULL,NULL,1,'Try a scratch task',0,'A scratch task isn''t in a project: its agent works in its own folder, with no repository. Ask it anything, or have it look across the board.','todo',NULL,NULL,NULL,0,NULL,NULL,NULL,NULL,NULL,'[]',NULL,NULL,NULL,NULL,0,'2026-11-29T09:29:04.600Z','2026-11-29T09:29:04.600Z','2026-11-29T09:29:04.600Z',0,NULL,NULL,NULL,'none',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,0,0,NULL,'[]',0,NULL,0,NULL,NULL,NULL,NULL,NULL,NULL,0,NULL,NULL,NULL,'7d47f51b-87f3-4019-b49b-a6f2d25bd616','[]',NULL,'[]',NULL,NULL,0,NULL,NULL,NULL,NULL);
CREATE TABLE task_queue (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    source TEXT NOT NULL,
    automation_run_id TEXT,
    created_at TEXT NOT NULL
  , hops INTEGER NOT NULL DEFAULT 0) STRICT;
CREATE TABLE task_steers (
    id TEXT PRIMARY KEY,
    seq INTEGER NOT NULL,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    run_id TEXT NOT NULL,
    text TEXT NOT NULL,
    source TEXT NOT NULL,
    automation_run_id TEXT,
    written INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
  , hops INTEGER NOT NULL DEFAULT 0) STRICT;
CREATE TABLE counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL) STRICT;
CREATE TABLE threads (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE thread_items (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    pos INTEGER NOT NULL,
    type TEXT NOT NULL,
    parent_id TEXT,
    write_no INTEGER,
    data TEXT NOT NULL,
    meta TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, id)
  ) STRICT, WITHOUT ROWID;
CREATE TABLE thread_requests (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    pos INTEGER NOT NULL,
    type TEXT NOT NULL,
    tool_call_id TEXT,
    write_no INTEGER,
    open INTEGER NOT NULL,
    data TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, id)
  ) STRICT, WITHOUT ROWID;
CREATE TABLE thread_events (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    type TEXT NOT NULL,
    data TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
  ) STRICT;
CREATE TABLE thread_tools (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    skills TEXT NOT NULL DEFAULT '[]',
    disabled_mcp_servers TEXT NOT NULL DEFAULT '[]'
  ) STRICT;
CREATE TABLE runs (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    kind TEXT NOT NULL DEFAULT 'prompt',
    status TEXT NOT NULL,
    out_offset INTEGER NOT NULL DEFAULT 0,
    stop TEXT NOT NULL DEFAULT 'none',
    stop_id TEXT,
    attention TEXT,
    result_error TEXT,
    saw_result INTEGER NOT NULL DEFAULT 0,
    finished INTEGER NOT NULL DEFAULT 0,
    between_turns INTEGER NOT NULL DEFAULT 0,
    write_no INTEGER,
    agent_at TEXT,
    turn_start_tokens INTEGER,
    turn_tokens INTEGER,
    session_id TEXT,
    cost_usd REAL NOT NULL DEFAULT 0,
    session_cost REAL,
    usage_at TEXT,
    usage_session TEXT,
    usage_snapshot TEXT,
    usage_tail TEXT,
    effort TEXT,
    config_dir TEXT,
    board_tools INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    ended_at TEXT
  , hops INTEGER NOT NULL DEFAULT 0, code_mode INTEGER NOT NULL DEFAULT 0) STRICT;
CREATE TABLE token_usage (
    run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    runtime TEXT NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    estimated INTEGER NOT NULL DEFAULT 0,
    cache_write_1h_tokens INTEGER,
    cache_write_5m_tokens INTEGER,
    PRIMARY KEY (run_id, model)
  ) STRICT;
CREATE TABLE call_usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    purpose TEXT NOT NULL,
    task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    config_id TEXT,
    model TEXT NOT NULL,
    runtime TEXT NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    call_id TEXT,
    cache_write_1h_tokens INTEGER,
    cache_write_5m_tokens INTEGER
  ) STRICT;
CREATE TABLE context_stats (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    run_id TEXT,
    kind TEXT NOT NULL,
    at TEXT NOT NULL,
    tokens INTEGER,
    start_tokens INTEGER,
    post_tokens INTEGER,
    max_tokens INTEGER,
    model TEXT,
    source TEXT,
    cost_usd REAL,
    duration_ms INTEGER
  ) STRICT;
CREATE TABLE checkpoints (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    n INTEGER NOT NULL,
    kind TEXT NOT NULL,
    sha TEXT NOT NULL,
    tree TEXT NOT NULL,
    head TEXT,
    before_n INTEGER,
    run_id TEXT,
    turn INTEGER,
    write_no INTEGER,
    status TEXT,
    session TEXT,
    agent_at TEXT,
    stats TEXT,
    stale INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    PRIMARY KEY (task_id, n)
  ) STRICT;
CREATE TABLE review_stats (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    round TEXT NOT NULL,
    run_id TEXT,
    at TEXT NOT NULL,
    verdict TEXT NOT NULL,
    serious INTEGER NOT NULL DEFAULT 0,
    minor INTEGER,
    minor_noted INTEGER NOT NULL DEFAULT 0,
    label TEXT,
    effort TEXT
  ) STRICT;
CREATE TABLE pr_watches (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    pr TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, pr)
  ) STRICT;
CREATE TABLE pr_states (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    pr_url TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, pr_url)
  ) STRICT;
CREATE TABLE documents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    label TEXT NOT NULL DEFAULT 'plan',
    version INTEGER NOT NULL,
    content TEXT NOT NULL,
    open INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
INSERT INTO documents VALUES(1,'a4f86a61-c0a5-49b5-956c-586349610aab','diagram',1,unistr('---\u000atitle: A task''s way across the board\u000a---\u000aflowchart TD\u000a    todo["To do"] -->|Start| progress["In progress"]\u000a    progress -->|"the agent asks"| attention["Needs attention"]\u000a    attention -->|"you reply"| progress\u000a    progress -->|"turn ends"| review["In review"]\u000a    review -->|"you ask for changes"| progress\u000a    review -->|"you approve"| merge["Ready for merge"]\u000a    merge -->|"the agent merges"| done["Done"]\u000a'),0,'2026-11-29T09:29:04.573Z','2026-11-29T09:29:04.573Z');
INSERT INTO documents VALUES(2,'d5c781d8-93b6-4d88-a61b-b56efc961776','plan',1,unistr('<h1>Dark mode</h1>\u000a<p class="sub">A sample plan. Reply in the task to change it; each turn keeps a version.</p>\u000a\u000a<div class="callout"><strong>In short:</strong> the site follows the system''s light or dark setting, and a toggle in the header overrides it. Colours move into CSS custom properties, so the dark palette is one more set of values.</div>\u000a\u000a<h2>Goal</h2>\u000a<table>\u000a  <thead><tr><th>Question</th><th>Answer</th></tr></thead>\u000a  <tbody>\u000a    <tr><td class="n">Default</td><td>Follows <code>prefers-color-scheme</code>.</td></tr>\u000a    <tr><td class="n">Override</td><td>A toggle in the header, remembered in local storage. <span class="pill ok">decided</span></td></tr>\u000a    <tr><td class="n">Out of scope</td><td>Per-page themes, and a theme editor. <span class="pill grey">later</span></td></tr>\u000a  </tbody>\u000a</table>\u000a\u000a<h2>How it works today</h2>\u000a<ul>\u000a  <li><code>styles/site.css</code>: every colour is written out where it''s used.</li>\u000a  <li><code>components/Header.tsx</code>: the header, where the toggle goes.</li>\u000a</ul>\u000a\u000a<h2>Approach</h2>\u000a<div class="grid2">\u000a  <div class="card"><h4>CSS custom properties <span class="pill ok">chosen</span></h4>Colours move into variables, with a dark set under <code>prefers-color-scheme: dark</code>. The toggle sets <code>data-theme</code> on the root element.</div>\u000a  <div class="card"><h4>A second stylesheet <span class="pill grey">not chosen</span></h4>Swapping whole stylesheets doubles what has to be kept in step, and flashes on load.</div>\u000a</div>\u000a<ia-diagram>\u000a<pre>flowchart LR\u000a  system["System setting"] --> toggle["Header toggle"] --> theme["data-theme"]\u000a</pre>\u000a</ia-diagram>\u000a\u000a<h2>Steps</h2>\u000a<ol class="steps">\u000a  <li><strong>Move every colour into custom properties</strong> One variable per role (background, text, accent). <span class="meta">Result: no visible change yet.</span></li>\u000a  <li><strong>Add the dark palette</strong> Check contrast against <span class="pill info">WCAG AA</span>. <span class="meta">Result: the site follows the system setting.</span></li>\u000a  <li><strong>Add the header toggle</strong> Remember its setting in local storage. <span class="meta">Result: the setting can be overridden.</span></li>\u000a</ol>\u000a<h3>The toggle</h3>\u000a<ia-html><template>\u000a  <style>\u000a    .toggle { display: inline-flex; gap: 2px; padding: 3px; border: 1px solid var(--line-strong); border-radius: 999px; background: var(--panel-2); }\u000a    button { border: 0; border-radius: 999px; padding: 4px 14px; background: none; color: var(--muted); font: 13px var(--font-sans); cursor: pointer; }\u000a    button.on { background: var(--accent); color: white; }\u000a  </style>\u000a  <div class="toggle"><button onclick="pick(this)">Light</button><button class="on" onclick="pick(this)">System</button><button onclick="pick(this)">Dark</button></div>\u000a  <script>\u000a    function pick(b) { document.querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b)); }\u000a  </script>\u000a</template></ia-html>\u000a\u000a<h2>Risks</h2>\u000a<div class="callout warn"><strong>Embeds:</strong> third-party widgets with their own colours won''t follow the theme.</div>\u000a\u000a<h2>Open questions</h2>\u000a<ia-question name="toggle-choices" type="radio" title="Which choices should the toggle offer?">\u000a  <option value="three" selected>Light, system and dark</option>\u000a  <option value="two">Only light and dark</option>\u000a</ia-question>\u000a<ia-question name="pages" type="checkbox" title="Which pages get the dark palette first?" other>\u000a  <option value="home" selected>Home</option>\u000a  <option value="docs">Docs</option>\u000a  <option value="blog">Blog</option>\u000a</ia-question>\u000a<ia-question name="notes" type="textarea" title="Anything else the plan should cover?" placeholder="Optional"></ia-question>\u000a'),0,'2026-11-29T09:29:04.585Z','2026-11-29T09:29:04.585Z');
INSERT INTO documents VALUES(3,'cd0dee53-cc08-4bc0-bc98-602791fd34b3','artifact',1,unistr('<!doctype html>\u000a<html lang="en">\u000a<head>\u000a<meta charset="utf-8">\u000a<title>Release notes</title>\u000a<style>\u000a  body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: #f4f3ef; font: 15px/1.5 system-ui, sans-serif; color: #1f1f1c; }\u000a  .card { width: min(420px, 90vw); background: #fff; border-radius: 16px; padding: 28px; box-shadow: 0 10px 30px rgba(0,0,0,.08); }\u000a  .tag { display: inline-block; font-size: 12px; font-weight: 600; letter-spacing: .04em; color: #3b5bdb; background: #edf2ff; border-radius: 999px; padding: 3px 10px; }\u000a  h1 { font-size: 22px; margin: 12px 0 16px; }\u000a  li { margin: 10px 0; }\u000a  li b { display: block; }\u000a  li span { color: #6b6b66; }\u000a</style>\u000a</head>\u000a<body>\u000a  <div class="card">\u000a    <span class="tag">Version 2.0</span>\u000a    <h1>What''s new</h1>\u000a    <ul>\u000a      <li><b>Plans</b><span>An agent writes an HTML plan you iterate on together.</span></li>\u000a      <li><b>Artifacts</b><span>Designed pages kept on the board, not uploaded anywhere.</span></li>\u000a      <li><b>Diagrams</b><span>Mermaid diagrams, drawn from the real code.</span></li>\u000a    </ul>\u000a  </div>\u000a</body>\u000a</html>\u000a'),0,'2026-11-29T09:29:04.597Z','2026-11-29T09:29:04.597Z');
CREATE TABLE permission_requests (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    write_no INTEGER NOT NULL,
    tool_name TEXT NOT NULL,
    input TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    kind TEXT NOT NULL DEFAULT 'tool',
    call_id TEXT,
    note TEXT,
    expires_at TEXT,
    rule TEXT,
    created_at TEXT NOT NULL
  , run_id TEXT, control_id TEXT, answered INTEGER NOT NULL DEFAULT 0) STRICT;
CREATE TABLE mcp_calls (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    args TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'executing',
    result TEXT,
    error TEXT,
    created_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE approval_log (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    request_id TEXT,
    tool_name TEXT NOT NULL,
    summary TEXT NOT NULL,
    rule TEXT NOT NULL,
    decision TEXT NOT NULL,
    outcome TEXT NOT NULL,
    answered_by TEXT,
    created_at TEXT NOT NULL,
    decided_at TEXT
  ) STRICT;
CREATE TABLE desktop_ops (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    run_id TEXT,
    op_id TEXT,
    tool TEXT NOT NULL,
    summary TEXT NOT NULL,
    args TEXT NOT NULL,
    status TEXT NOT NULL,
    result TEXT,
    boot TEXT NOT NULL,
    created_at TEXT NOT NULL,
    finished_at TEXT
  ) STRICT;
CREATE TABLE skill_sources (
    id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    git_ref TEXT,
    subdir TEXT,
    name TEXT NOT NULL,
    commit_sha TEXT,
    synced_at TEXT,
    error TEXT,
    notes TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE agent_skills (
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    content TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    source_id TEXT REFERENCES skill_sources(id) ON DELETE CASCADE,
    source_path TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE agent_mcp_servers (
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    config TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    auto_allow INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE agent_tool_switches (
    scope TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (scope, scope_id, item_id)
  ) STRICT;
CREATE TABLE project_agent_tools (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    disabled_skills TEXT NOT NULL DEFAULT '[]',
    disabled_mcp_servers TEXT NOT NULL DEFAULT '[]',
    seen TEXT NOT NULL DEFAULT '{}'
  ) STRICT;
CREATE TABLE automations (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    trigger TEXT NOT NULL,
    action TEXT NOT NULL,
    token TEXT NOT NULL,
    secret TEXT,
    next_run_at TEXT,
    last_run_at TEXT,
    active_hours TEXT,
    precheck TEXT,
    budget_usd REAL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE automation_runs (
    id TEXT PRIMARY KEY,
    automation_id TEXT NOT NULL REFERENCES automations(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    status TEXT NOT NULL,
    detail TEXT,
    task_id TEXT,
    agent_run_id TEXT,
    delivery_id TEXT,
    event TEXT,
    count INTEGER NOT NULL DEFAULT 1,
    batch_key TEXT,
    batch_id TEXT,
    payload TEXT,
    due_at TEXT,
    outcome TEXT,
    cost_usd REAL,
    created_at TEXT NOT NULL,
    finished_at TEXT
  ) STRICT;
CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    graph TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE workflow_runs (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    source TEXT NOT NULL,
    state TEXT NOT NULL,
    head TEXT,
    task_run TEXT,
    graph TEXT NOT NULL,
    nodes TEXT NOT NULL DEFAULT '{}',
    rounds TEXT NOT NULL DEFAULT '{}',
    detail TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    finished_at TEXT
  ) STRICT;
CREATE TABLE pens (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    position REAL NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    color TEXT NOT NULL DEFAULT '',
    thread_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE docs (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    slug TEXT NOT NULL,
    title TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (profile_id, slug)
  ) STRICT;
CREATE TABLE doc_versions (
    id TEXT PRIMARY KEY,
    doc_id TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    message TEXT,
    task_id TEXT,
    run_id TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (doc_id, number)
  ) STRICT;
CREATE TABLE doc_pages (
    version_id TEXT NOT NULL REFERENCES doc_versions(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    title TEXT NOT NULL,
    format TEXT NOT NULL,
    source TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (version_id, path)
  ) STRICT;
CREATE TABLE doc_labels (
    doc_id TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY (doc_id, label)
  ) STRICT;
CREATE TABLE doc_images (
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (profile_id, sha256)
  ) STRICT;
CREATE TABLE doc_version_images (
    version_id TEXT NOT NULL REFERENCES doc_versions(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    PRIMARY KEY (version_id, name)
  ) STRICT;
CREATE TABLE doc_comments (
    id INTEGER PRIMARY KEY,
    version_id TEXT NOT NULL REFERENCES doc_versions(id) ON DELETE CASCADE,
    page_path TEXT NOT NULL,
    quote TEXT NOT NULL,
    prefix TEXT NOT NULL DEFAULT '',
    suffix TEXT NOT NULL DEFAULT '',
    comment TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    sent_at TEXT
  ) STRICT;
CREATE TABLE docs_site_clients (
    site_url TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    created_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE docs_site_connections (
    profile_id TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
    site_url TEXT NOT NULL,
    kind TEXT NOT NULL,
    access_token TEXT NOT NULL,
    refresh_token TEXT,
    expires_at INTEGER,
    login TEXT,
    connected_at TEXT NOT NULL
  ) STRICT;
CREATE TABLE docs_site_published (
    doc_id TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    site_url TEXT NOT NULL,
    remote_slug TEXT NOT NULL,
    remote_version INTEGER NOT NULL,
    local_version INTEGER NOT NULL,
    url TEXT NOT NULL,
    version_url TEXT NOT NULL,
    login TEXT,
    published_at TEXT NOT NULL,
    PRIMARY KEY (doc_id, site_url)
  ) STRICT;
CREATE TABLE links (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    mode TEXT NOT NULL,
    url TEXT,
    token TEXT,
    ssh TEXT,
    uplink INTEGER NOT NULL DEFAULT 0,
    last_seen TEXT,
    created_at TEXT NOT NULL
  , mesh INTEGER NOT NULL DEFAULT 1) STRICT;
CREATE TABLE device_tokens (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    last_used_at TEXT
  ) STRICT;
CREATE TABLE push_subscriptions (
    id TEXT PRIMARY KEY,
    endpoint TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL DEFAULT 'web',
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    device_id TEXT,
    events TEXT NOT NULL,
    created_at TEXT NOT NULL,
    last_sent_at TEXT,
    last_error TEXT
  ) STRICT;
CREATE TABLE push_answer_tokens (
    token_hash TEXT PRIMARY KEY,
    request_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL,
    claimed_at TEXT,
    expires_at TEXT
  ) STRICT;
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
INSERT INTO settings VALUES('settings_sync_since','2026-11-29T09:29:04.425Z');
CREATE TABLE setting_versions (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    vv TEXT NOT NULL DEFAULT '{}',
    changed_at TEXT NOT NULL DEFAULT '',
    changed_by TEXT NOT NULL DEFAULT '',
    lost TEXT NOT NULL DEFAULT '[]',
    seen TEXT,
    since TEXT NOT NULL DEFAULT ''
  ) STRICT;
INSERT INTO setting_versions VALUES('global/default_model','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/default_effort','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/default_permission_mode','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/release_prereleases','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/terminal_tools','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_fold_turns','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_draft_cards','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_check_ins','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_a2ui','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_code_mode','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('global/experiment_learning','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/default_model','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/default_output_style','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/github_account','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/limit_wait','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/limit_switch','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/merge_approval','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/require_pr_approval','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/agent_access','[]','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','[]','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/approval_rules','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/exists','true','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','true','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/asana_enabled','true','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','true','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/telemetry','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/telemetry_titles','true','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','true','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/tint','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/reviewers','[]','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','[]','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/summarizers','[]','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','[]','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/assistant_config_id','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/threads_config_id','null','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','null','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/tool_switches','{}','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','{}','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('profile/Default/config/Default','true','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','true','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('config/Default/show_usage','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
INSERT INTO setting_versions VALUES('config/Default/restart_window','false','{"79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf":1}','','79e2610b44414fad302fb6f8b837eab2f12fb51134dc73ff69a00358eb82dedf','[]','false','2026-11-29T09:29:04.425Z');
CREATE TABLE telemetry_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    target TEXT NOT NULL,
    row TEXT NOT NULL,
    at TEXT NOT NULL
  ) STRICT;
CREATE TABLE profile_former_names (
      name TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE
    ) STRICT;
CREATE TABLE sign_ins (
      id TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
      origin TEXT NOT NULL,
      login_url TEXT NOT NULL,
      username TEXT NOT NULL,
      password TEXT NOT NULL,
      label TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      last_used_at TEXT
    ) STRICT;
CREATE TABLE space_teleports (
        import_id TEXT PRIMARY KEY,
        space_id TEXT NOT NULL,
        app TEXT NOT NULL,
        label TEXT NOT NULL,
        site_count INTEGER NOT NULL,
        expires_at TEXT,
        created_at TEXT NOT NULL
      ) STRICT;
CREATE TABLE run_grants (
      run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
      task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
      PRIMARY KEY (run_id, task_id)
    ) STRICT;
CREATE TABLE learning_objectives (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      text TEXT NOT NULL,
      core INTEGER NOT NULL DEFAULT 1,
      refs TEXT NOT NULL DEFAULT '[]',
      kinds TEXT NOT NULL DEFAULT '[]',
      check_command TEXT,
      retired INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT;
CREATE TABLE learning_questions (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      objectives TEXT NOT NULL DEFAULT '[]',
      kind TEXT NOT NULL,
      final INTEGER NOT NULL DEFAULT 0,
      prompt TEXT NOT NULL,
      options TEXT,
      starter TEXT,
      language TEXT,
      expected TEXT NOT NULL,
      check_command TEXT,
      commit_sha TEXT,
      request_id TEXT,
      asked_at TEXT NOT NULL,
      answer TEXT,
      answered_at TEXT,
      mark TEXT,
      hinted INTEGER NOT NULL DEFAULT 0,
      feedback TEXT,
      marked_at TEXT,
      UNIQUE (subject_id, number)
    ) STRICT;
CREATE TABLE IF NOT EXISTS "learning_subjects" (
      id TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
      project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      scope TEXT NOT NULL DEFAULT '',
      guide TEXT,
      task_id TEXT,
      commit_sha TEXT,
      status TEXT NOT NULL DEFAULT 'learning',
      known_at TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      summary TEXT
    , build_model TEXT, guide_at TEXT, guide_comment_seq INTEGER NOT NULL DEFAULT 0) STRICT;
CREATE TABLE learning_prepared (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      objectives TEXT NOT NULL DEFAULT '[]',
      kind TEXT NOT NULL,
      final INTEGER NOT NULL DEFAULT 0,
      prompt TEXT NOT NULL,
      options TEXT,
      starter TEXT,
      language TEXT,
      expected TEXT NOT NULL,
      check_command TEXT,
      commit_sha TEXT,
      question_id TEXT,
      created_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT;
CREATE TABLE learning_guide_pages (
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      path TEXT NOT NULL,
      title TEXT NOT NULL,
      position INTEGER NOT NULL,
      content TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      PRIMARY KEY (subject_id, path)
    ) STRICT;
CREATE TABLE learning_guide_comments (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      page TEXT NOT NULL,
      quote TEXT NOT NULL DEFAULT '',
      anchor TEXT NOT NULL DEFAULT '{}',
      messages TEXT NOT NULL DEFAULT '[]',
      resolved INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT;
PRAGMA writable_schema=ON;
CREATE TABLE IF NOT EXISTS sqlite_sequence(name,seq);
DELETE FROM sqlite_sequence;
INSERT INTO sqlite_sequence VALUES('documents',3);
CREATE TRIGGER agent_tool_switches_profile AFTER DELETE ON profiles BEGIN
    DELETE FROM agent_tool_switches WHERE scope = 'profile' AND scope_id = OLD.id;
  END;
CREATE TRIGGER agent_tool_switches_project AFTER DELETE ON projects BEGIN
    DELETE FROM agent_tool_switches WHERE scope = 'project' AND scope_id = OLD.id;
  END;
CREATE TRIGGER agent_tool_switches_skill AFTER DELETE ON agent_skills BEGIN
    DELETE FROM agent_tool_switches WHERE item_id = OLD.id;
  END;
CREATE TRIGGER agent_tool_switches_server AFTER DELETE ON agent_mcp_servers BEGIN
    DELETE FROM agent_tool_switches WHERE item_id = OLD.id;
  END;
CREATE INDEX tasks_project ON tasks(project_id, kind);
CREATE INDEX tasks_profile ON tasks(profile_id, kind);
CREATE INDEX tasks_parent ON tasks(parent_id);
CREATE UNIQUE INDEX tasks_one_assistant ON tasks(profile_id) WHERE task_type = 'assistant';
CREATE UNIQUE INDEX tasks_one_pens_thread ON tasks(profile_id) WHERE task_type = 'pens';
CREATE INDEX tasks_pen ON tasks(pen_id) WHERE pen_id IS NOT NULL;
CREATE INDEX tasks_merges_into ON tasks(merges_into) WHERE merges_into IS NOT NULL;
CREATE INDEX task_queue_task ON task_queue(task_id, seq);
CREATE INDEX task_steers_task ON task_steers(task_id, seq);
CREATE UNIQUE INDEX thread_items_pos ON thread_items(task_id, pos);
CREATE INDEX thread_items_user_time ON thread_items(type, created_at) WHERE type = 'user_message';
CREATE UNIQUE INDEX thread_requests_pos ON thread_requests(task_id, pos);
CREATE INDEX runs_status ON runs(status);
CREATE INDEX runs_task ON runs(task_id, created_at);
CREATE INDEX call_usage_time ON call_usage(at);
CREATE INDEX call_usage_task ON call_usage(task_id);
CREATE INDEX context_stats_time ON context_stats(at);
CREATE INDEX context_stats_task ON context_stats(task_id, at);
CREATE INDEX review_stats_task ON review_stats(task_id, at);
CREATE INDEX review_stats_time ON review_stats(at);
CREATE UNIQUE INDEX documents_task ON documents(task_id, label, version);
CREATE INDEX permission_requests_call ON permission_requests(call_id);
CREATE INDEX permission_requests_task ON permission_requests(task_id, status);
CREATE INDEX permission_requests_expiry ON permission_requests(expires_at) WHERE status = 'pending' AND expires_at IS NOT NULL;
CREATE INDEX approval_log_profile ON approval_log(profile_id, created_at);
CREATE INDEX approval_log_request ON approval_log(request_id);
CREATE UNIQUE INDEX desktop_ops_op ON desktop_ops(task_id, op_id) WHERE op_id IS NOT NULL;
CREATE INDEX desktop_ops_task ON desktop_ops(task_id, created_at);
CREATE UNIQUE INDEX agent_skills_name ON agent_skills(ifnull(project_id, ''), name);
CREATE UNIQUE INDEX agent_mcp_servers_name ON agent_mcp_servers(ifnull(project_id, ''), name);
CREATE INDEX automations_project ON automations(project_id);
CREATE INDEX automations_profile ON automations(profile_id);
CREATE INDEX automation_runs_automation ON automation_runs(automation_id, created_at);
CREATE INDEX automation_runs_status ON automation_runs(status, due_at);
CREATE INDEX automation_runs_delivery ON automation_runs(automation_id, delivery_id);
CREATE INDEX automation_runs_task ON automation_runs(task_id);
CREATE INDEX automation_runs_agent_run ON automation_runs(agent_run_id);
CREATE INDEX workflows_project ON workflows(project_id);
CREATE INDEX workflow_runs_task ON workflow_runs(task_id, workflow_id);
CREATE INDEX workflow_runs_state ON workflow_runs(state);
CREATE UNIQUE INDEX pens_name ON pens(profile_id, name COLLATE NOCASE);
CREATE INDEX docs_profile_folder ON docs(profile_id, folder);
CREATE INDEX doc_version_images_sha ON doc_version_images(sha256);
CREATE INDEX doc_comments_version ON doc_comments(version_id, page_path);
CREATE INDEX push_answer_tokens_request ON push_answer_tokens(request_id, host_id);
CREATE INDEX telemetry_outbox_target ON telemetry_outbox(target, id);
CREATE INDEX permission_requests_run ON permission_requests(run_id) WHERE run_id IS NOT NULL;
CREATE INDEX sign_ins_profile ON sign_ins (profile_id, origin);
CREATE INDEX space_teleports_space ON space_teleports (space_id);
CREATE INDEX tasks_lead ON tasks(lead_id) WHERE lead_id IS NOT NULL;
CREATE INDEX run_grants_task ON run_grants(task_id);
CREATE INDEX tasks_learning_subject ON tasks(learning_subject_id) WHERE learning_subject_id IS NOT NULL;
CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)
      WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX learning_subjects_name_no_project ON learning_subjects(profile_id, name COLLATE NOCASE)
      WHERE project_id IS NULL;
CREATE INDEX learning_subjects_project ON learning_subjects(project_id);
CREATE INDEX learning_subjects_profile ON learning_subjects(profile_id);
PRAGMA writable_schema=OFF;
COMMIT;
