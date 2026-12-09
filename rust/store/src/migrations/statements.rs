//! The statements of the migrations after the first, as apps/server/migrations/*.ts write them (to the byte: SQLite
//! keeps a CREATE statement's text, and ALTER TABLE edits it). What runs them, and when, is in mod.rs.

/// `2026-11-13-permission-request-runs`.
pub(super) const M_2026_11_13_PERMISSION_REQUEST_RUNS: &[&str] = &[
    r#"ALTER TABLE permission_requests ADD COLUMN run_id TEXT"#,
    r#"ALTER TABLE permission_requests ADD COLUMN control_id TEXT"#,
    r#"ALTER TABLE permission_requests ADD COLUMN answered INTEGER NOT NULL DEFAULT 0"#,
    r#"CREATE INDEX permission_requests_run ON permission_requests(run_id) WHERE run_id IS NOT NULL"#,
];

/// `2026-11-15-message-hops`.
pub(super) const M_2026_11_15_MESSAGE_HOPS: &[&str] = &[
    r#"ALTER TABLE task_queue ADD COLUMN hops INTEGER NOT NULL DEFAULT 0"#,
    r#"ALTER TABLE task_steers ADD COLUMN hops INTEGER NOT NULL DEFAULT 0"#,
    r#"ALTER TABLE runs ADD COLUMN hops INTEGER NOT NULL DEFAULT 0"#,
];

/// `2026-11-16-link-mesh`.
pub(super) const M_2026_11_16_LINK_MESH: &[&str] =
    &[r#"ALTER TABLE links ADD COLUMN mesh INTEGER NOT NULL DEFAULT 1"#];

/// `2026-11-16-profile-former-names`.
pub(super) const M_2026_11_16_PROFILE_FORMER_NAMES: &[&str] =
    &[r#"CREATE TABLE profile_former_names (
      name TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE
    ) STRICT"#];

/// `2026-11-16-sign-ins`.
pub(super) const M_2026_11_16_SIGN_INS: &[&str] = &[
    r#"CREATE TABLE sign_ins (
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
    ) STRICT"#,
    r#"CREATE INDEX sign_ins_profile ON sign_ins (profile_id, origin)"#,
];

/// `2026-11-16-space-teleports`.
pub(super) const M_2026_11_16_SPACE_TELEPORTS: &[&str] = &[
    r#"
      CREATE TABLE space_teleports (
        import_id TEXT PRIMARY KEY,
        space_id TEXT NOT NULL,
        app TEXT NOT NULL,
        label TEXT NOT NULL,
        site_count INTEGER NOT NULL,
        expires_at TEXT,
        created_at TEXT NOT NULL
      ) STRICT"#,
    r#"CREATE INDEX space_teleports_space ON space_teleports (space_id)"#,
];

/// `2026-11-19-model-fallback`.
pub(super) const M_2026_11_19_MODEL_FALLBACK: &[&str] =
    &[r#"ALTER TABLE tasks ADD COLUMN model_fallback TEXT"#];

/// `2026-11-20-review-unread`.
pub(super) const M_2026_11_20_REVIEW_UNREAD: &[&str] =
    &[r#"ALTER TABLE tasks ADD COLUMN review_unread INTEGER NOT NULL DEFAULT 0"#];

/// `2026-11-21-acp-command`.
pub(super) const M_2026_11_21_ACP_COMMAND: &[&str] =
    &[r#"ALTER TABLE agent_configs ADD COLUMN command TEXT"#];

/// `2026-11-24-output-style`.
pub(super) const M_2026_11_24_OUTPUT_STYLE: &[&str] =
    &[r#"ALTER TABLE tasks ADD COLUMN output_style TEXT"#];

/// `2026-11-26-code-mode`.
pub(super) const M_2026_11_26_CODE_MODE: &[&str] =
    &[r#"ALTER TABLE runs ADD COLUMN code_mode INTEGER NOT NULL DEFAULT 0"#];

/// `2026-11-26-default-output-style`.
pub(super) const M_2026_11_26_DEFAULT_OUTPUT_STYLE: &[&str] = &[
    r#"ALTER TABLE projects ADD COLUMN output_style TEXT"#,
    r#"ALTER TABLE profiles ADD COLUMN default_output_style TEXT"#,
];

/// `2026-11-27-task-sets`.
pub(super) const M_2026_11_27_TASK_SETS: &[&str] = &[
    r#"ALTER TABLE tasks ADD COLUMN lead_id TEXT"#,
    r#"ALTER TABLE tasks ADD COLUMN set_branch TEXT"#,
    r#"CREATE INDEX tasks_lead ON tasks(lead_id) WHERE lead_id IS NOT NULL"#,
];

/// `2026-11-28-run-grants`.
pub(super) const M_2026_11_28_RUN_GRANTS: &[&str] = &[
    r#"CREATE TABLE run_grants (
      run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
      task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
      PRIMARY KEY (run_id, task_id)
    ) STRICT"#,
    r#"CREATE INDEX run_grants_task ON run_grants(task_id)"#,
];

/// `2026-11-29-learning`.
pub(super) const M_2026_11_29_LEARNING: &[&str] = &[
    r#"CREATE TABLE learning_subjects (
      id TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      scope TEXT NOT NULL DEFAULT '',
      guide TEXT,
      task_id TEXT,
      commit_sha TEXT,
      status TEXT NOT NULL DEFAULT 'learning',
      known_at TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL
    ) STRICT"#,
    r#"CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)"#,
    r#"CREATE INDEX learning_subjects_project ON learning_subjects(project_id)"#,
    r#"CREATE TABLE learning_objectives (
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
    ) STRICT"#,
    r#"CREATE TABLE learning_questions (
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
    ) STRICT"#,
    r#"ALTER TABLE tasks ADD COLUMN learning_subject_id TEXT"#,
    r#"CREATE INDEX tasks_learning_subject ON tasks(learning_subject_id) WHERE learning_subject_id IS NOT NULL"#,
];

/// `2026-11-30-learning-summary`.
pub(super) const M_2026_11_30_LEARNING_SUMMARY: &[&str] =
    &[r#"ALTER TABLE learning_subjects ADD COLUMN summary TEXT"#];

/// `2026-12-01-learning-without-project`.
pub(super) const M_2026_12_01_LEARNING_WITHOUT_PROJECT: &[&str] = &[
    r#"CREATE TABLE learning_subjects_new (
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
    ) STRICT"#,
    r#"INSERT INTO learning_subjects_new
      (id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, created_at, updated_at, summary)
      SELECT id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, created_at, updated_at, summary
      FROM learning_subjects"#,
    r#"DROP TABLE learning_subjects"#,
    r#"ALTER TABLE learning_subjects_new RENAME TO learning_subjects"#,
    r#"CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)
      WHERE project_id IS NOT NULL"#,
    r#"CREATE UNIQUE INDEX learning_subjects_name_no_project ON learning_subjects(profile_id, name COLLATE NOCASE)
      WHERE project_id IS NULL"#,
    r#"CREATE INDEX learning_subjects_project ON learning_subjects(project_id)"#,
    r#"CREATE INDEX learning_subjects_profile ON learning_subjects(profile_id)"#,
];

/// `2026-12-02-learning-build-model`.
pub(super) const M_2026_12_02_LEARNING_BUILD_MODEL: &[&str] =
    &[r#"ALTER TABLE learning_subjects ADD COLUMN build_model TEXT"#];

/// `2026-12-02-learning-prepared`.
pub(super) const M_2026_12_02_LEARNING_PREPARED: &[&str] = &[r#"CREATE TABLE learning_prepared (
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
    ) STRICT"#];

/// `2026-12-03-learning-guide`.
pub(super) const M_2026_12_03_LEARNING_GUIDE: &[&str] = &[
    r#"ALTER TABLE learning_subjects ADD COLUMN guide_at TEXT"#,
    r#"ALTER TABLE learning_subjects ADD COLUMN guide_comment_seq INTEGER NOT NULL DEFAULT 0"#,
    r#"CREATE TABLE learning_guide_pages (
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      path TEXT NOT NULL,
      title TEXT NOT NULL,
      position INTEGER NOT NULL,
      content TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      PRIMARY KEY (subject_id, path)
    ) STRICT"#,
    r#"CREATE TABLE learning_guide_comments (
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
    ) STRICT"#,
];

/// `2026-12-04-learning-projects`.
pub(super) const M_2026_12_04_LEARNING_PROJECTS: &[&str] =
    &[r#"ALTER TABLE learning_subjects ADD COLUMN projects TEXT NOT NULL DEFAULT '[]'"#];

/// `2026-12-07-project-images`.
pub(super) const M_2026_12_07_PROJECT_IMAGES: &[&str] = &[
    r#"CREATE TABLE project_images (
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
    ) STRICT"#,
    r#"CREATE INDEX project_images_project ON project_images (project_id, created_at)"#,
    r#"CREATE INDEX project_images_task ON project_images (task_id)"#,
];
