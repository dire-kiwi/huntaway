import { assert, describe, it } from "@effect/vitest"
import { ProfileId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import type { MentionBoard } from "./mentions.ts"
import { mentionsNote } from "./mentions.ts"

const [me, work, secret] = [ProfileId.make("me"), ProfileId.make("work"), ProfileId.make("secret")]
const proj = (id: string, profile_id: ProfileId, key: string, name: string, repo_path: string) => ({
  id: ProjectId.make(id),
  profile_id,
  key,
  name,
  repo_path,
  archived_at: null,
})
const task = (id: string, profile_id: ProfileId, project_id: string | null, number: number, title: string, status: "todo" | "in_review") => ({
  id: TaskId.make(id),
  profile_id,
  project_id: project_id === null ? null : ProjectId.make(project_id),
  number,
  title,
  status,
})

const board: MentionBoard = {
  profiles: [
    { id: me, name: "personal", agent_access: [] },
    { id: work, name: "work", agent_access: ["personal"] },
    { id: secret, name: "secret", agent_access: [] },
  ],
  projects: [
    proj("ha", me, "HA", "Huntaway", "/src/huntaway"),
    proj("sd", work, "SD", "Site deploy", "/src/sd"),
    proj("sec", secret, "SEC", "Secrets", "/src/sec"),
  ],
  tasks: [
    task("own", me, "ha", 1, "This one", "todo"),
    task("other", me, "ha", 2, "Fix the board", "in_review"),
    task("theirs", work, "sd", 1, "Deploy previews", "todo"),
    task("hidden", secret, "sec", 1, "Hidden", "todo"),
    task("notes", me, null, 3, "Notes", "todo"),
  ],
}
const own = { id: TaskId.make("own"), profile_id: me }
const theirs = { id: TaskId.make("theirs"), profile_id: work }

describe("mentionsNote", () => {
  it("describes visible keys, ignores inaccessible/archived/non-key tokens, and caps at twelve", () => {
    assert.strictEqual(
      mentionsNote(own, "Look at HA and HA-2, then work:SD-1. HA again.", board),
      '\n\n[Mentions, from the board:\n- HA: project "Huntaway" (repository /src/huntaway)\n- HA-2: task "Fix the board" in project "Huntaway" (in review)\n- work:SD-1: task "Deploy previews" in project "Site deploy" on profile work\'s board (todo)]',
    )
    assert.include(mentionsNote(own, "see work:SD", board), '- work:SD: project "Site deploy" on profile work\'s board (repository /src/sd)')
    assert.strictEqual(mentionsNote(own, "S-3", board), '\n\n[Mentions, from the board:\n- S-3: task "Notes" (todo)]')

    for (const text of ["secret:SEC secret:SEC-1 SEC", "SD SD-1", "HA-1", "HA-99 nope:HA", "ha Ha HAT XHA src/HA/x HA/x me@HA #HA !HA"]) {
      assert.strictEqual(mentionsNote(own, text, board), "", text)
    }
    assert.strictEqual(mentionsNote(theirs, "personal:HA HA", board), "")
    const archived = { ...board, projects: board.projects.map((p) => (p.key === "HA" ? { ...p, archived_at: Timestamp.make("2026-11-11T00:00:00Z") } : p)) }
    assert.strictEqual(mentionsNote(own, "HA", archived), "")
    const many: MentionBoard = { ...board, projects: Array.from({ length: 14 }, (_, i) => proj(`p${i}`, me, `K${i}`, `P${i}`, `/p${i}`)) }
    assert.strictEqual(mentionsNote(own, many.projects.map((p) => p.key).join(" "), many).split("\n- ").length - 1, 12)
  })
})
