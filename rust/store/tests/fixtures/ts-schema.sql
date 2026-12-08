-- pragma journal_mode = wal
-- pragma page_size = 4096
-- pragma auto_vacuum = 0
-- pragma encoding = UTF-8
-- pragma user_version = 0
-- pragma application_id = 0
-- migration 2026-11-12-initial
-- migration 2026-11-13-permission-request-runs
-- migration 2026-11-15-message-hops
-- migration 2026-11-16-link-mesh
-- migration 2026-11-16-profile-former-names
-- migration 2026-11-16-sign-ins
-- migration 2026-11-16-space-teleports
-- migration 2026-11-19-model-fallback
-- migration 2026-11-20-review-unread
-- migration 2026-11-21-acp-command
-- migration 2026-11-24-output-style
-- migration 2026-11-26-code-mode
-- migration 2026-11-26-default-output-style
-- migration 2026-11-27-task-sets
-- migration 2026-11-28-run-grants
-- migration 2026-11-29-learning
-- migration 2026-11-30-learning-summary
-- migration 2026-12-01-learning-without-project
-- migration 2026-12-02-learning-build-model
-- migration 2026-12-02-learning-prepared
-- migration 2026-12-03-learning-guide
-- migration 2026-12-04-learning-projects
-- migration 2026-12-07-project-images
-- index agent_mcp_servers_name on agent_mcp_servers
CREATE UNIQUE INDEX agent_mcp_servers_name ON agent_mcp_servers(ifnull(project_id, ''), name);

-- index agent_skills_name on agent_skills
CREATE UNIQUE INDEX agent_skills_name ON agent_skills(ifnull(project_id, ''), name);

-- index approval_log_profile on approval_log
CREATE INDEX approval_log_profile ON approval_log(profile_id, created_at);

-- index approval_log_request on approval_log
CREATE INDEX approval_log_request ON approval_log(request_id);

-- index automation_runs_agent_run on automation_runs
CREATE INDEX automation_runs_agent_run ON automation_runs(agent_run_id);

-- index automation_runs_automation on automation_runs
CREATE INDEX automation_runs_automation ON automation_runs(automation_id, created_at);

-- index automation_runs_delivery on automation_runs
CREATE INDEX automation_runs_delivery ON automation_runs(automation_id, delivery_id);

-- index automation_runs_status on automation_runs
CREATE INDEX automation_runs_status ON automation_runs(status, due_at);

-- index automation_runs_task on automation_runs
CREATE INDEX automation_runs_task ON automation_runs(task_id);

-- index automations_profile on automations
CREATE INDEX automations_profile ON automations(profile_id);

-- index automations_project on automations
CREATE INDEX automations_project ON automations(project_id);

-- index call_usage_task on call_usage
CREATE INDEX call_usage_task ON call_usage(task_id);

-- index call_usage_time on call_usage
CREATE INDEX call_usage_time ON call_usage(at);

-- index context_stats_task on context_stats
CREATE INDEX context_stats_task ON context_stats(task_id, at);

-- index context_stats_time on context_stats
CREATE INDEX context_stats_time ON context_stats(at);

-- index desktop_ops_op on desktop_ops
CREATE UNIQUE INDEX desktop_ops_op ON desktop_ops(task_id, op_id) WHERE op_id IS NOT NULL;

-- index desktop_ops_task on desktop_ops
CREATE INDEX desktop_ops_task ON desktop_ops(task_id, created_at);

-- index doc_comments_version on doc_comments
CREATE INDEX doc_comments_version ON doc_comments(version_id, page_path);

-- index doc_version_images_sha on doc_version_images
CREATE INDEX doc_version_images_sha ON doc_version_images(sha256);

-- index docs_profile_folder on docs
CREATE INDEX docs_profile_folder ON docs(profile_id, folder);

-- index documents_task on documents
CREATE UNIQUE INDEX documents_task ON documents(task_id, label, version);

-- index learning_subjects_name on learning_subjects
CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)
      WHERE project_id IS NOT NULL;

-- index learning_subjects_name_no_project on learning_subjects
CREATE UNIQUE INDEX learning_subjects_name_no_project ON learning_subjects(profile_id, name COLLATE NOCASE)
      WHERE project_id IS NULL;

-- index learning_subjects_profile on learning_subjects
CREATE INDEX learning_subjects_profile ON learning_subjects(profile_id);

-- index learning_subjects_project on learning_subjects
CREATE INDEX learning_subjects_project ON learning_subjects(project_id);

-- index pens_name on pens
CREATE UNIQUE INDEX pens_name ON pens(profile_id, name COLLATE NOCASE);

-- index permission_requests_call on permission_requests
CREATE INDEX permission_requests_call ON permission_requests(call_id);

-- index permission_requests_expiry on permission_requests
CREATE INDEX permission_requests_expiry ON permission_requests(expires_at) WHERE status = 'pending' AND expires_at IS NOT NULL;

-- index permission_requests_run on permission_requests
CREATE INDEX permission_requests_run ON permission_requests(run_id) WHERE run_id IS NOT NULL;

-- index permission_requests_task on permission_requests
CREATE INDEX permission_requests_task ON permission_requests(task_id, status);

-- index project_images_project on project_images
CREATE INDEX project_images_project ON project_images (project_id, created_at);

-- index project_images_task on project_images
CREATE INDEX project_images_task ON project_images (task_id);

-- index push_answer_tokens_request on push_answer_tokens
CREATE INDEX push_answer_tokens_request ON push_answer_tokens(request_id, host_id);

-- index review_stats_task on review_stats
CREATE INDEX review_stats_task ON review_stats(task_id, at);

-- index review_stats_time on review_stats
CREATE INDEX review_stats_time ON review_stats(at);

-- index run_grants_task on run_grants
CREATE INDEX run_grants_task ON run_grants(task_id);

-- index runs_status on runs
CREATE INDEX runs_status ON runs(status);

-- index runs_task on runs
CREATE INDEX runs_task ON runs(task_id, created_at);

-- index sign_ins_profile on sign_ins
CREATE INDEX sign_ins_profile ON sign_ins (profile_id, origin);

-- index space_teleports_space on space_teleports
CREATE INDEX space_teleports_space ON space_teleports (space_id);

-- index sqlite_autoindex_agent_configs_1 on agent_configs
-- (made by SQLite)

-- index sqlite_autoindex_agent_mcp_servers_1 on agent_mcp_servers
-- (made by SQLite)

-- index sqlite_autoindex_agent_skills_1 on agent_skills
-- (made by SQLite)

-- index sqlite_autoindex_agent_tool_switches_1 on agent_tool_switches
-- (made by SQLite)

-- index sqlite_autoindex_approval_log_1 on approval_log
-- (made by SQLite)

-- index sqlite_autoindex_automation_runs_1 on automation_runs
-- (made by SQLite)

-- index sqlite_autoindex_automations_1 on automations
-- (made by SQLite)

-- index sqlite_autoindex_checkpoints_1 on checkpoints
-- (made by SQLite)

-- index sqlite_autoindex_counters_1 on counters
-- (made by SQLite)

-- index sqlite_autoindex_desktop_ops_1 on desktop_ops
-- (made by SQLite)

-- index sqlite_autoindex_device_tokens_1 on device_tokens
-- (made by SQLite)

-- index sqlite_autoindex_device_tokens_2 on device_tokens
-- (made by SQLite)

-- index sqlite_autoindex_doc_images_1 on doc_images
-- (made by SQLite)

-- index sqlite_autoindex_doc_labels_1 on doc_labels
-- (made by SQLite)

-- index sqlite_autoindex_doc_pages_1 on doc_pages
-- (made by SQLite)

-- index sqlite_autoindex_doc_version_images_1 on doc_version_images
-- (made by SQLite)

-- index sqlite_autoindex_doc_versions_1 on doc_versions
-- (made by SQLite)

-- index sqlite_autoindex_doc_versions_2 on doc_versions
-- (made by SQLite)

-- index sqlite_autoindex_docs_1 on docs
-- (made by SQLite)

-- index sqlite_autoindex_docs_2 on docs
-- (made by SQLite)

-- index sqlite_autoindex_docs_site_clients_1 on docs_site_clients
-- (made by SQLite)

-- index sqlite_autoindex_docs_site_connections_1 on docs_site_connections
-- (made by SQLite)

-- index sqlite_autoindex_docs_site_published_1 on docs_site_published
-- (made by SQLite)

-- index sqlite_autoindex_learning_guide_comments_1 on learning_guide_comments
-- (made by SQLite)

-- index sqlite_autoindex_learning_guide_comments_2 on learning_guide_comments
-- (made by SQLite)

-- index sqlite_autoindex_learning_guide_pages_1 on learning_guide_pages
-- (made by SQLite)

-- index sqlite_autoindex_learning_objectives_1 on learning_objectives
-- (made by SQLite)

-- index sqlite_autoindex_learning_objectives_2 on learning_objectives
-- (made by SQLite)

-- index sqlite_autoindex_learning_prepared_1 on learning_prepared
-- (made by SQLite)

-- index sqlite_autoindex_learning_prepared_2 on learning_prepared
-- (made by SQLite)

-- index sqlite_autoindex_learning_questions_1 on learning_questions
-- (made by SQLite)

-- index sqlite_autoindex_learning_questions_2 on learning_questions
-- (made by SQLite)

-- index sqlite_autoindex_learning_subjects_1 on learning_subjects
-- (made by SQLite)

-- index sqlite_autoindex_links_1 on links
-- (made by SQLite)

-- index sqlite_autoindex_mcp_calls_1 on mcp_calls
-- (made by SQLite)

-- index sqlite_autoindex_migrations_1 on migrations
-- (made by SQLite)

-- index sqlite_autoindex_pens_1 on pens
-- (made by SQLite)

-- index sqlite_autoindex_permission_requests_1 on permission_requests
-- (made by SQLite)

-- index sqlite_autoindex_pr_states_1 on pr_states
-- (made by SQLite)

-- index sqlite_autoindex_pr_watches_1 on pr_watches
-- (made by SQLite)

-- index sqlite_autoindex_profile_former_names_1 on profile_former_names
-- (made by SQLite)

-- index sqlite_autoindex_profiles_1 on profiles
-- (made by SQLite)

-- index sqlite_autoindex_project_agent_tools_1 on project_agent_tools
-- (made by SQLite)

-- index sqlite_autoindex_project_images_1 on project_images
-- (made by SQLite)

-- index sqlite_autoindex_projects_1 on projects
-- (made by SQLite)

-- index sqlite_autoindex_push_answer_tokens_1 on push_answer_tokens
-- (made by SQLite)

-- index sqlite_autoindex_push_subscriptions_1 on push_subscriptions
-- (made by SQLite)

-- index sqlite_autoindex_push_subscriptions_2 on push_subscriptions
-- (made by SQLite)

-- index sqlite_autoindex_run_grants_1 on run_grants
-- (made by SQLite)

-- index sqlite_autoindex_runs_1 on runs
-- (made by SQLite)

-- index sqlite_autoindex_setting_versions_1 on setting_versions
-- (made by SQLite)

-- index sqlite_autoindex_settings_1 on settings
-- (made by SQLite)

-- index sqlite_autoindex_sign_ins_1 on sign_ins
-- (made by SQLite)

-- index sqlite_autoindex_skill_sources_1 on skill_sources
-- (made by SQLite)

-- index sqlite_autoindex_space_teleports_1 on space_teleports
-- (made by SQLite)

-- index sqlite_autoindex_task_steers_1 on task_steers
-- (made by SQLite)

-- index sqlite_autoindex_tasks_1 on tasks
-- (made by SQLite)

-- index sqlite_autoindex_thread_events_1 on thread_events
-- (made by SQLite)

-- index sqlite_autoindex_thread_tools_1 on thread_tools
-- (made by SQLite)

-- index sqlite_autoindex_threads_1 on threads
-- (made by SQLite)

-- index sqlite_autoindex_token_usage_1 on token_usage
-- (made by SQLite)

-- index sqlite_autoindex_workflow_runs_1 on workflow_runs
-- (made by SQLite)

-- index sqlite_autoindex_workflows_1 on workflows
-- (made by SQLite)

-- index task_queue_task on task_queue
CREATE INDEX task_queue_task ON task_queue(task_id, seq);

-- index task_steers_task on task_steers
CREATE INDEX task_steers_task ON task_steers(task_id, seq);

-- index tasks_lead on tasks
CREATE INDEX tasks_lead ON tasks(lead_id) WHERE lead_id IS NOT NULL;

-- index tasks_learning_subject on tasks
CREATE INDEX tasks_learning_subject ON tasks(learning_subject_id) WHERE learning_subject_id IS NOT NULL;

-- index tasks_merges_into on tasks
CREATE INDEX tasks_merges_into ON tasks(merges_into) WHERE merges_into IS NOT NULL;

-- index tasks_one_assistant on tasks
CREATE UNIQUE INDEX tasks_one_assistant ON tasks(profile_id) WHERE task_type = 'assistant';

-- index tasks_one_pens_thread on tasks
CREATE UNIQUE INDEX tasks_one_pens_thread ON tasks(profile_id) WHERE task_type = 'pens';

-- index tasks_parent on tasks
CREATE INDEX tasks_parent ON tasks(parent_id);

-- index tasks_pen on tasks
CREATE INDEX tasks_pen ON tasks(pen_id) WHERE pen_id IS NOT NULL;

-- index tasks_profile on tasks
CREATE INDEX tasks_profile ON tasks(profile_id, kind);

-- index tasks_project on tasks
CREATE INDEX tasks_project ON tasks(project_id, kind);

-- index telemetry_outbox_target on telemetry_outbox
CREATE INDEX telemetry_outbox_target ON telemetry_outbox(target, id);

-- index thread_items_pos on thread_items
CREATE UNIQUE INDEX thread_items_pos ON thread_items(task_id, pos);

-- index thread_items_user_time on thread_items
CREATE INDEX thread_items_user_time ON thread_items(type, created_at) WHERE type = 'user_message';

-- index thread_requests_pos on thread_requests
CREATE UNIQUE INDEX thread_requests_pos ON thread_requests(task_id, pos);

-- index workflow_runs_state on workflow_runs
CREATE INDEX workflow_runs_state ON workflow_runs(state);

-- index workflow_runs_task on workflow_runs
CREATE INDEX workflow_runs_task ON workflow_runs(task_id, workflow_id);

-- index workflows_project on workflows
CREATE INDEX workflows_project ON workflows(project_id);

-- table agent_configs on agent_configs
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

-- table agent_mcp_servers on agent_mcp_servers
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

-- table agent_skills on agent_skills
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

-- table agent_tool_switches on agent_tool_switches
CREATE TABLE agent_tool_switches (
    scope TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (scope, scope_id, item_id)
  ) STRICT;

-- table approval_log on approval_log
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

-- table automation_runs on automation_runs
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

-- table automations on automations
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

-- table call_usage on call_usage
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

-- table checkpoints on checkpoints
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

-- table context_stats on context_stats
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

-- table counters on counters
CREATE TABLE counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL) STRICT;

-- table desktop_ops on desktop_ops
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

-- table device_tokens on device_tokens
CREATE TABLE device_tokens (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    last_used_at TEXT
  ) STRICT;

-- table doc_comments on doc_comments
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

-- table doc_images on doc_images
CREATE TABLE doc_images (
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    sha256 TEXT NOT NULL,
    data BLOB NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (profile_id, sha256)
  ) STRICT;

-- table doc_labels on doc_labels
CREATE TABLE doc_labels (
    doc_id TEXT NOT NULL REFERENCES docs(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY (doc_id, label)
  ) STRICT;

-- table doc_pages on doc_pages
CREATE TABLE doc_pages (
    version_id TEXT NOT NULL REFERENCES doc_versions(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    title TEXT NOT NULL,
    format TEXT NOT NULL,
    source TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY (version_id, path)
  ) STRICT;

-- table doc_version_images on doc_version_images
CREATE TABLE doc_version_images (
    version_id TEXT NOT NULL REFERENCES doc_versions(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    PRIMARY KEY (version_id, name)
  ) STRICT;

-- table doc_versions on doc_versions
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

-- table docs on docs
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

-- table docs_site_clients on docs_site_clients
CREATE TABLE docs_site_clients (
    site_url TEXT PRIMARY KEY,
    client_id TEXT NOT NULL,
    created_at TEXT NOT NULL
  ) STRICT;

-- table docs_site_connections on docs_site_connections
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

-- table docs_site_published on docs_site_published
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

-- table documents on documents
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

-- table learning_guide_comments on learning_guide_comments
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

-- table learning_guide_pages on learning_guide_pages
CREATE TABLE learning_guide_pages (
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      path TEXT NOT NULL,
      title TEXT NOT NULL,
      position INTEGER NOT NULL,
      content TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      PRIMARY KEY (subject_id, path)
    ) STRICT;

-- table learning_objectives on learning_objectives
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

-- table learning_prepared on learning_prepared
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

-- table learning_questions on learning_questions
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

-- table learning_subjects on learning_subjects
CREATE TABLE "learning_subjects" (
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
    , build_model TEXT, guide_at TEXT, guide_comment_seq INTEGER NOT NULL DEFAULT 0, projects TEXT NOT NULL DEFAULT '[]') STRICT;

-- table links on links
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

-- table mcp_calls on mcp_calls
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

-- table migrations on migrations
CREATE TABLE migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT;

-- table pens on pens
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

-- table permission_requests on permission_requests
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

-- table pr_states on pr_states
CREATE TABLE pr_states (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    pr_url TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, pr_url)
  ) STRICT;

-- table pr_watches on pr_watches
CREATE TABLE pr_watches (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    pr TEXT NOT NULL,
    state TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (task_id, pr)
  ) STRICT;

-- table profile_former_names on profile_former_names
CREATE TABLE profile_former_names (
      name TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE
    ) STRICT;

-- table profiles on profiles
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

-- table project_agent_tools on project_agent_tools
CREATE TABLE project_agent_tools (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    disabled_skills TEXT NOT NULL DEFAULT '[]',
    disabled_mcp_servers TEXT NOT NULL DEFAULT '[]',
    seen TEXT NOT NULL DEFAULT '{}'
  ) STRICT;

-- table project_images on project_images
CREATE TABLE project_images (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
      attached INTEGER NOT NULL,
      title TEXT NOT NULL,
      prompt TEXT NOT NULL,
      aspect_ratio TEXT,
      name TEXT NOT NULL,
      size INTEGER NOT NULL,
      created_at TEXT NOT NULL
    ) STRICT;

-- table projects on projects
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

-- table push_answer_tokens on push_answer_tokens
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

-- table push_subscriptions on push_subscriptions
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

-- table review_stats on review_stats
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

-- table run_grants on run_grants
CREATE TABLE run_grants (
      run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
      task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
      PRIMARY KEY (run_id, task_id)
    ) STRICT;

-- table runs on runs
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

-- table setting_versions on setting_versions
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

-- table settings on settings
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;

-- table sign_ins on sign_ins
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

-- table skill_sources on skill_sources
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

-- table space_teleports on space_teleports
CREATE TABLE space_teleports (
        import_id TEXT PRIMARY KEY,
        space_id TEXT NOT NULL,
        app TEXT NOT NULL,
        label TEXT NOT NULL,
        site_count INTEGER NOT NULL,
        expires_at TEXT,
        created_at TEXT NOT NULL
      ) STRICT;

-- table sqlite_sequence on sqlite_sequence
CREATE TABLE sqlite_sequence(name,seq);

-- table task_queue on task_queue
CREATE TABLE task_queue (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    text TEXT NOT NULL,
    source TEXT NOT NULL,
    automation_run_id TEXT,
    created_at TEXT NOT NULL
  , hops INTEGER NOT NULL DEFAULT 0) STRICT;

-- table task_steers on task_steers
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

-- table tasks on tasks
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

-- table telemetry_outbox on telemetry_outbox
CREATE TABLE telemetry_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    target TEXT NOT NULL,
    row TEXT NOT NULL,
    at TEXT NOT NULL
  ) STRICT;

-- table thread_events on thread_events
CREATE TABLE thread_events (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    type TEXT NOT NULL,
    data TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
  ) STRICT;

-- table thread_items on thread_items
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

-- table thread_requests on thread_requests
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

-- table thread_tools on thread_tools
CREATE TABLE thread_tools (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    skills TEXT NOT NULL DEFAULT '[]',
    disabled_mcp_servers TEXT NOT NULL DEFAULT '[]'
  ) STRICT;

-- table threads on threads
CREATE TABLE threads (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
  ) STRICT;

-- table token_usage on token_usage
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

-- table workflow_runs on workflow_runs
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

-- table workflows on workflows
CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    graph TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
  ) STRICT;

-- trigger agent_tool_switches_profile on profiles
CREATE TRIGGER agent_tool_switches_profile AFTER DELETE ON profiles BEGIN
    DELETE FROM agent_tool_switches WHERE scope = 'profile' AND scope_id = OLD.id;
  END;

-- trigger agent_tool_switches_project on projects
CREATE TRIGGER agent_tool_switches_project AFTER DELETE ON projects BEGIN
    DELETE FROM agent_tool_switches WHERE scope = 'project' AND scope_id = OLD.id;
  END;

-- trigger agent_tool_switches_server on agent_mcp_servers
CREATE TRIGGER agent_tool_switches_server AFTER DELETE ON agent_mcp_servers BEGIN
    DELETE FROM agent_tool_switches WHERE item_id = OLD.id;
  END;

-- trigger agent_tool_switches_skill on agent_skills
CREATE TRIGGER agent_tool_switches_skill AFTER DELETE ON agent_skills BEGIN
    DELETE FROM agent_tool_switches WHERE item_id = OLD.id;
  END;

