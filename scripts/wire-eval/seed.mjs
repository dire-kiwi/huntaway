// Deterministic PRNG and SQLite realistic dataset seeder for wire-eval (HE-159).
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"

export function mulberry32(seed) {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) | 0
    let t = Math.imul(a ^ (a >>> 15), 1 | a)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const TOPICS = [
  "websocket backpressure",
  "SQLite WAL checkpoint",
  "worktree cleanup race",
  "relay ticket expiry",
  "thread window pagination",
  "merge queue restack",
  "OAuth token refresh",
  "GitHub PR check watcher",
  "MCP approval rule matcher",
  "settings sync conflict",
  "desktop frame capture",
  "mobile offline queue",
  "plugin sandbox CSP",
  "agent context compaction",
  "dev server port detection",
  "diff syntax highlighting",
]

const FILES = [
  "apps/server/src/board/Board.ts",
  "apps/server/src/platform/Events.ts",
  "apps/server/src/hosts/pipe.ts",
  "apps/server/src/hosts/Relay.ts",
  "apps/server/src/threads/Threads.ts",
  "apps/server/src/threads/ThreadStore.ts",
  "apps/server/src/tasks/TaskRepo.ts",
  "apps/server/src/runs/claude/output.ts",
  "packages/client/src/board/watch.ts",
  "packages/client/src/board/hostBoard.ts",
  "packages/client/src/thread/thread.ts",
  "apps/web/src/components/board/TaskBoard.tsx",
]

const pick = (rng, list) => list[Math.floor(rng() * list.length)]

function makeDescription(rng, i) {
  const topic = pick(rng, TOPICS)
  const file1 = pick(rng, FILES)
  const file2 = pick(rng, FILES)
  const lines = [
    `## Context (task #${i})`,
    `Investigate and fix ${topic} observed during multi-host sessions under load.`,
    `Relevant files: \`${file1}\` and \`${file2}\`.`,
    "",
    "### Acceptance criteria",
    `- Reproduce ${topic} in an isolated unit/service test using TestClock.`,
    `- Verify wire compatibility across hub and linked hosts (protocol v1).`,
    `- Run \`pnpm check\` and \`pnpm test\` with zero warnings.`,
  ]
  if (rng() < 0.35) {
    lines.push(
      "",
      "### Observed trace",
      "```",
      `[12:04:${String(i % 60).padStart(2, "0")}] warn task=t-${i} topic="${topic}" seq=${1000 + i * 7} elapsed_ms=${Math.round(rng() * 800)}`,
      `  at ${file1}:${20 + (i % 180)}`,
      `  at ${file2}:${10 + (i % 120)}`,
      "```",
    )
  }
  return lines.join("\n")
}

function makeReview(rng, taskId, i, done) {
  const topic = pick(rng, TOPICS)
  const file = pick(rng, FILES)
  const summary = [
    `Reviewed changes for **${topic}** in \`${file}\`.`,
    `Verified transaction boundaries, error tagging, and Effect v4 conventions.`,
    `Checked edge cases around reconnect, empty inputs, and concurrent subscribers (commit \`${(0x1000000 + i * 7919).toString(16)}\`).`,
  ].join(" ")
  const issues =
    !done && rng() < 0.25
      ? [
          `In \`${file}\`, handle cancellation cleanly when the subscriber disconnects mid-stream (case #${i}).`,
          `Add a regression test asserting bounded memory when the peer stalls.`,
        ]
      : []
  const state = issues.length > 0 ? "issues" : "passed"
  const threadId = `rev-${taskId}`
  const reviewer2 =
    rng() < 0.4
      ? [
          {
            thread_id: `rev2-${taskId}`,
            label: "Codex · gpt-5.1",
            state,
            summary: `Second-pass review on ${topic}: ${summary}`,
            issues,
            verdict: state === "passed" ? "pass" : "issues",
          },
        ]
      : []
  return {
    thread_id: threadId,
    state,
    head: `${(0x10000000 + i * 2654435761).toString(16).padStart(8, "0")}abcdef1234567890abcdef1234567890`,
    summary,
    issues,
    verdict: state === "passed" ? "pass" : "issues",
    fixes: issues.length > 0 ? 1 : 0,
    extra_rounds: 0,
    updated_at: "2026-11-15T10:00:00.000Z",
    started_at: "2026-11-15T09:56:00.000Z",
    reviewers: [
      {
        thread_id: threadId,
        label: "Claude · opus",
        state,
        summary,
        issues,
        verdict: state === "passed" ? "pass" : "issues",
      },
      ...reviewer2,
    ],
  }
}

function makeSummaries(rng, taskId, i) {
  const topic = pick(rng, TOPICS)
  const file1 = pick(rng, FILES)
  const file2 = pick(rng, FILES)
  const text = [
    `### Summary of changes (#${i})`,
    `- Refactored ${topic} in \`${file1}\` to avoid redundant serialization and keep hot paths bounded.`,
    `- Updated \`${file2}\` with targeted decoding and strict schema coverage.`,
    `- Added unit and integration tests covering reconnects, replay, and error paths.`,
    "",
    `All checks (\`pnpm check\`, \`pnpm test\`) passed on the final commit.`,
  ].join("\n")
  return [
    {
      thread_id: `sum-${taskId}`,
      label: "Claude · haiku",
      name: "Changes",
      state: "done",
      head: `${(0x20000000 + i * 1597334677).toString(16).padStart(8, "0")}abcdef`,
      text,
      updated_at: "2026-11-15T10:05:00.000Z",
    },
  ]
}

export function seedDatabase(dataDir, scale) {
  const dbPath = join(dataDir, "board.db")
  const db = new DatabaseSync(dbPath)
  const rng = mulberry32(20261210)
  const nowIso = "2026-12-10T11:00:00.000Z"
  const oldDoneIso = "2026-11-20T15:30:00.000Z"
  const recentDoneIso = "2026-12-09T18:00:00.000Z"

  db.exec("BEGIN")
  try {
    const profileId = "prof-eval"
    const configId = "cfg-eval-claude"
    db.prepare(`INSERT INTO agent_configs (id, name, config_dir, created_at, agent) VALUES (?, ?, ?, ?, ?)`).run(
      configId,
      "Claude",
      "/nonexistent/claude",
      "2026-01-01T00:00:00.000Z",
      "claude",
    )
    db.prepare(`INSERT INTO profiles (id, name, created_at, claude_config_ids) VALUES (?, ?, ?, ?)`).run(
      profileId,
      "Eval",
      "2026-01-01T00:00:00.000Z",
      JSON.stringify([configId]),
    )

    const activeProjects = [
      { id: "proj-core", name: "Core", key: "COR" },
      { id: "proj-web", name: "Web", key: "WEB" },
      { id: "proj-mobile", name: "Mobile", key: "MOB" },
      { id: "proj-infra", name: "Infra", key: "INF" },
    ]
    const archivedProjects = [
      { id: "proj-legacy-1", name: "Legacy API", key: "LEG" },
      { id: "proj-legacy-2", name: "Old CLI", key: "CLI" },
    ]

    const insertProject = db.prepare(
      `INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, next_number, created_at, archived_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    )
    for (const p of activeProjects) {
      insertProject.run(
        p.id,
        profileId,
        p.name,
        p.key,
        `/nonexistent/${p.id}`,
        `/nonexistent/${p.id}/scratch`,
        `/nonexistent/${p.id}/wt`,
        scale + 10,
        "2026-02-01T00:00:00.000Z",
        null,
      )
    }
    for (const p of archivedProjects) {
      insertProject.run(
        p.id,
        profileId,
        p.name,
        p.key,
        `/nonexistent/${p.id}`,
        `/nonexistent/${p.id}/scratch`,
        `/nonexistent/${p.id}/wt`,
        scale + 10,
        "2026-01-15T00:00:00.000Z",
        "2026-09-01T00:00:00.000Z",
      )
    }

    const insertTask = db.prepare(
      `INSERT INTO tasks (
         id, profile_id, project_id, kind, parent_id, task_type, number, position,
         title, description, status, resolution, done_at, starred, pr_url, todos, context,
         cost_usd, last_activity_at, created_at, updated_at,
         use_worktree, branch, base_branch, worktree_state,
         session_id, running, model, claude_config_id, auto_allow, review, summaries
       ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    )

    const activeTaskIds = []
    let reviewThreadsInserted = 0

    // Active projects' tasks: ~82% done (archived > 2d), ~6% done (recent), ~12% active across todo/in_progress/in_review
    for (let i = 1; i <= scale; i++) {
      const project = activeProjects[(i - 1) % activeProjects.length]
      const taskId = `task-${String(i).padStart(5, "0")}`
      const roll = rng()
      const isOldDone = roll < 0.82
      const isRecentDone = !isOldDone && roll < 0.88
      const status = isOldDone || isRecentDone ? "done" : roll < 0.92 ? "in_review" : roll < 0.96 ? "in_progress" : "todo"
      const done = status === "done"
      const doneAt = isOldDone ? oldDoneIso : isRecentDone ? recentDoneIso : null
      const hasReview = done || status === "in_review"
      const review = hasReview ? makeReview(rng, taskId, i, done) : null
      const summaries = hasReview && (done || rng() < 0.5) ? makeSummaries(rng, taskId, i) : []
      const todos =
        status === "in_progress"
          ? [
              { text: "Investigate root cause and measure baseline", status: "completed" },
              { text: "Implement minimal wire-compatible fix", status: "in_progress" },
              { text: "Add tests and run pnpm check", status: "pending" },
            ]
          : []
      const context = {
        tokens: 25000 + Math.floor(rng() * 95000),
        max_tokens: 200000,
        compact_at: 160000,
        model: "claude-opus-4-6",
        updated_at: doneAt ?? nowIso,
        detail_at: null,
      }
      const topic = pick(rng, TOPICS)
      insertTask.run(
        taskId,
        profileId,
        project.id,
        "task",
        null,
        null,
        i,
        i,
        `Improve ${topic} (#${i})`,
        makeDescription(rng, i),
        status,
        done ? "done" : null,
        doneAt,
        rng() < 0.04 ? 1 : 0,
        hasReview ? `https://github.com/example/${project.id}/pull/${100 + i}` : null,
        JSON.stringify(todos),
        JSON.stringify(context),
        Math.round(rng() * 450) / 100,
        doneAt ?? nowIso,
        "2026-10-01T00:00:00.000Z",
        doneAt ?? nowIso,
        1,
        `ia/${project.key.toLowerCase()}-${i}-${topic.replace(/\s+/g, "-")}`,
        "main",
        done ? "none" : "ready",
        `sess-${taskId}`,
        0,
        "claude-opus-4-6",
        configId,
        JSON.stringify(done ? [] : ["Bash(pnpm test:*)", "Read"]),
        review ? JSON.stringify(review) : null,
        JSON.stringify(summaries),
      )

      if (!done) activeTaskIds.push(taskId)

      // Insert review & summary child threads (kind='review'), ~45% of reviewed tasks have them stored
      if (review && rng() < 0.45) {
        insertTask.run(
          review.thread_id,
          profileId,
          project.id,
          "review",
          taskId,
          null,
          0,
          0,
          `Review of ${project.key}-${i}`,
          "",
          "done",
          "done",
          doneAt ?? nowIso,
          0,
          null,
          "[]",
          JSON.stringify(context),
          0.35,
          doneAt ?? nowIso,
          "2026-10-01T00:00:00.000Z",
          doneAt ?? nowIso,
          0,
          null,
          null,
          "none",
          `sess-${review.thread_id}`,
          0,
          "claude-opus-4-6",
          configId,
          "[]",
          null,
          "[]",
        )
        reviewThreadsInserted += 1
        if (summaries.length > 0) {
          insertTask.run(
            summaries[0].thread_id,
            profileId,
            project.id,
            "review",
            taskId,
            "summary",
            0,
            0,
            `Summary of ${project.key}-${i}`,
            "",
            "done",
            "done",
            doneAt ?? nowIso,
            0,
            null,
            "[]",
            null,
            0.08,
            doneAt ?? nowIso,
            "2026-10-01T00:00:00.000Z",
            doneAt ?? nowIso,
            0,
            null,
            null,
            "none",
            null,
            0,
            "claude-haiku-4-5",
            configId,
            "[]",
            null,
            "[]",
          )
          reviewThreadsInserted += 1
        }
      }
    }

    // Archived projects' tasks: 20% of scale
    const archivedTaskCount = Math.round(scale * 0.2)
    for (let i = 1; i <= archivedTaskCount; i++) {
      const project = archivedProjects[(i - 1) % archivedProjects.length]
      const taskId = `arch-task-${String(i).padStart(5, "0")}`
      const review = makeReview(rng, taskId, scale + i, true)
      const summaries = makeSummaries(rng, taskId, scale + i)
      insertTask.run(
        taskId,
        profileId,
        project.id,
        "task",
        null,
        null,
        i,
        i,
        `Legacy ${pick(rng, TOPICS)} (#${i})`,
        makeDescription(rng, scale + i),
        "done",
        "done",
        oldDoneIso,
        0,
        `https://github.com/example/${project.id}/pull/${i}`,
        "[]",
        null,
        1.2,
        oldDoneIso,
        "2026-05-01T00:00:00.000Z",
        oldDoneIso,
        1,
        `ia/leg-${i}`,
        "main",
        "none",
        null,
        0,
        "claude-opus-4-6",
        configId,
        "[]",
        JSON.stringify(review),
        JSON.stringify(summaries),
      )
    }

    // Seed a realistic 400-item coding thread on the first active task
    const threadTaskId = activeTaskIds[0] ?? "task-00001"
    const threadItemCount = 400
    db.prepare(`INSERT INTO threads (task_id, seq, created_at) VALUES (?, ?, ?)`).run(threadTaskId, threadItemCount, "2026-12-10T10:00:00.000Z")
    const insertItem = db.prepare(
      `INSERT INTO thread_items (task_id, id, pos, type, parent_id, write_no, data, meta, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    )
    const insertEvent = db.prepare(`INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (?, ?, ?, ?, ?)`)

    for (let pos = 0; pos < threadItemCount; pos++) {
      const createdAt = `2026-12-10T10:${String(Math.floor(pos / 60)).padStart(2, "0")}:${String(pos % 60).padStart(2, "0")}.000Z`
      let item
      if (pos % 25 === 0) {
        item = {
          id: `legacy:${pos + 1}`,
          type: "user_message",
          text: `Step ${pos / 25 + 1}: Please check ${pick(rng, FILES)} and make sure the edge cases around ${pick(rng, TOPICS)} are handled cleanly.`,
          created_at: createdAt,
        }
      } else if (pos % 10 === 1) {
        item = {
          id: `legacy:${pos + 1}:0`,
          type: "reasoning",
          text: `Let me inspect ${pick(rng, FILES)} and trace how messages flow across the socket boundary. ${"Analyzing state transitions and backpressure invariants. ".repeat(4)}`,
          created_at: createdAt,
        }
      } else if (pos % 10 === 9) {
        item = {
          id: `legacy:${pos + 1}:0`,
          type: "assistant_message",
          text: [
            `Updated \`${pick(rng, FILES)}\` to handle **${pick(rng, TOPICS)}**:`,
            "",
            "- Avoided redundant encoding on unchanged fields",
            "- Kept wire compatibility with protocol v1 peers",
            "- Verified test suite passes cleanly",
          ].join("\n"),
          created_at: createdAt,
        }
      } else if (pos % 30 === 5) {
        const subPrompt = `Explore ${pick(rng, FILES)} and report every call site of ${pick(rng, TOPICS)}. `.repeat(15)
        item = {
          id: `toolu_sub_${pos}`,
          type: "tool_call",
          name: "Agent",
          kind: "subagent",
          title: `Research ${pick(rng, TOPICS)}`,
          input: { description: `Research ${pick(rng, TOPICS)}`, prompt: subPrompt, subagent_type: "Explore" },
          status: "completed",
          result: { content: `Found 12 call sites across 4 packages.\n${"- apps/server/src/platform/Events.ts:110 emits board event\n".repeat(30)}` },
          subagent: { status: "completed", agent_type: "Explore", tool_uses: 8, summary: `Completed audit of ${pick(rng, TOPICS)}.` },
          created_at: createdAt,
        }
      } else {
        const file = pick(rng, FILES)
        const isRead = pos % 3 === 0
        const isShell = pos % 3 === 1
        const contentLines = isRead
          ? Array.from({ length: 65 }, (_, ln) => `${ln + 1}: export const line_${pos}_${ln} = (${ln} * 31) ^ 0x${(pos + ln).toString(16)} // ${file}`).join(
              "\n",
            )
          : isShell
            ? Array.from({ length: 40 }, (_, ln) => ` ✓ test/suite_${ln}.test.ts (${(ln % 9) + 1} tests) ${10 + ln}ms`).join("\n")
            : `Updated ${file} (+${(pos % 20) + 2} -${(pos % 10) + 1} lines)`
        item = {
          id: `toolu_${pos}`,
          type: "tool_call",
          name: isRead ? "Read" : isShell ? "Bash" : "Edit",
          kind: isRead ? "read" : isShell ? "shell" : "edit",
          ...(isRead ? { path: file } : isShell ? { command: `pnpm test ${file}` } : { path: file }),
          input: isRead
            ? { file_path: file, offset: 1, limit: 200 }
            : isShell
              ? { command: `pnpm test ${file}`, description: "Run targeted tests" }
              : { file_path: file, old_string: `const oldVal_${pos} = true\n`, new_string: `const newVal_${pos} = false\n` },
          status: "completed",
          result: { content: contentLines, ...(isShell ? { exit_code: 0 } : {}) },
          created_at: createdAt,
        }
      }
      insertItem.run(threadTaskId, item.id, pos, item.type, null, pos + 1, JSON.stringify(item), "{}", createdAt, createdAt)
      const ev = { type: "item.added", thread_id: threadTaskId, seq: pos + 1, item }
      insertEvent.run(threadTaskId, pos + 1, "item.added", JSON.stringify(ev), createdAt)
    }

    db.exec("COMMIT")
    return {
      totalTaskRows: scale + archivedTaskCount + reviewThreadsInserted,
      activeProjectTasks: scale,
      archivedProjectTasks: archivedTaskCount,
      reviewThreads: reviewThreadsInserted,
      activeTaskIds,
      threadTaskId,
      threadItemCount,
    }
  } catch (err) {
    db.exec("ROLLBACK")
    throw err
  } finally {
    db.close()
  }
}
