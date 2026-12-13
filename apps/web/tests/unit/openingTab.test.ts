import { describe, expect, it } from "@effect/vitest"
import { Timestamp } from "@huntaway/contracts"
import { openingTab } from "../../src/components/task/openingTab"

const AT = Timestamp.make("2026-10-26T09:00:00.000Z")
type Opened = Parameters<typeof openingTab>[0] & object
const task = (fields: Partial<Opened> = {}): Opened => ({
  kind: "task",
  task_type: null,
  labels: [],
  work_dir: null,
  status: "in_review",
  running: false,
  document_at: null,
  ...fields,
})
const labelled = (more: Partial<Opened>) => task({ labels: ["diagram", "plan"], ...more })

describe("openingTab", () => {
  it("a task that makes only documents opens on the thread until its document is ready", () => {
    for (const label of ["plan", "artifact", "diagram"] as const) {
      const t = (more: Partial<Opened>) => task({ labels: [label], work_dir: "documents/t", ...more })
      for (const status of ["todo", "backlog"] as const) expect(openingTab(t({ status }))).toBe("thread")
      expect(openingTab(t({}))).toBe("thread")
      expect(openingTab(t({ status: "in_progress", running: true, document_at: AT }))).toBe("thread")
      expect(openingTab(t({ status: "in_progress", document_at: AT }))).toBe("thread")
      expect(openingTab(t({ status: "needs_attention", document_at: AT }))).toBe("thread")
      for (const status of ["in_review", "done", "todo", "backlog"] as const) expect(openingTab(t({ status, document_at: AT }))).toBe(label)
    }
  })

  it("a labelled task opens on its first label's document once it's ready, else as other tasks", () => {
    expect([
      openingTab(labelled({ status: "todo" })),
      openingTab(labelled({})),
      openingTab(labelled({ status: "in_progress", running: true, document_at: AT })),
      openingTab(labelled({ document_at: AT })),
      openingTab(labelled({ labels: [], document_at: AT })),
      openingTab(labelled({ task_type: "scratch", labels: ["artifact"], document_at: AT, status: "done" })),
    ]).toEqual(["details", "thread", "thread", "plan", "thread", "artifact"])
  })

  it("other tasks open on their details until started, then on the thread", () => {
    for (const task_type of [null, "scratch"] as const) {
      expect([
        openingTab(task({ task_type, status: "todo" })),
        openingTab(task({ task_type, status: "backlog" })),
        openingTab(task({ task_type, status: "in_progress", running: true })),
        openingTab(task({ task_type })),
      ]).toEqual(["details", "details", "thread", "thread"])
    }
    expect(openingTab(task({ task_type: "scratch", work_dir: "/chat", status: "todo" }))).toBe("details")
    expect(openingTab(undefined)).toBe("thread")
  })

  it("the profile's assistant opens on its thread, in To do too", () => {
    for (const status of ["todo", "needs_attention", "in_progress"] as const) expect(openingTab(task({ task_type: "assistant", status }))).toBe("thread")
    expect(openingTab(task({ task_type: "scratch", status: "todo" }))).toBe("details")
  })

  it("a learning subject's thread opens on its thread, in To do too", () => {
    for (const status of ["todo", "needs_attention", "in_progress"] as const) expect(openingTab(task({ task_type: "learning", status }))).toBe("thread")
  })
})
