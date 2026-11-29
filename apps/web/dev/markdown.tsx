// HE-141 (G1.3), for development only (see markdown.html): the thread's MarkdownView drawing a fixture of
// rust/markdown, on a board that has the tasks the fixture's keys name, for scripts/ui-compare.mjs to compare with the
// GPUI renderer's page (rust/web's ?page=markdown).
import { RegistryProvider } from "@effect/atom-react"
import { boardAtom, emptyBoard, type Board } from "@huntaway/client"
import { createRoot } from "react-dom/client"
import code from "../../../rust/markdown/fixtures/code.md?raw"
import more from "../../../rust/markdown/fixtures/more.md?raw"
import prose from "../../../rust/markdown/fixtures/prose.md?raw"
import { MarkdownView } from "../src/components/task/thread/MarkdownView"

const params = new URLSearchParams(window.location.search)
const docs = { prose, code, more }
const name = params.get("doc")
const doc = name === "code" || name === "more" ? name : "prose"

/** The tasks the fixtures' keys name: HE-12 on this profile, SD-3 on the profile "work". */
const task = (id: string, number: number, project: string, profile: string, title: string) => ({
  id,
  number,
  title,
  kind: "task",
  task_type: "task",
  project_id: project,
  group_name: null,
  host_id: "h1",
  profile_id: profile,
})
// The board's types are its wire's; the few fields these keys are resolved by are all this page has.
const board = {
  ...emptyBoard,
  profiles: [
    { host_id: "h1", id: "p1", name: "personal" },
    { host_id: "h1", id: "p2", name: "work" },
  ],
  projects: [
    { id: "pr1", key: "HE", host_id: "h1", profile_id: "p1" },
    { id: "pr2", key: "SD", host_id: "h1", profile_id: "p2" },
  ],
  tasks: { t1: task("t1", 12, "pr1", "p1", "Port the board"), t2: task("t2", 3, "pr2", "p2", "Ship it") },
} as unknown as Board

const root = document.getElementById("root")
if (root)
  createRoot(root).render(
    <RegistryProvider initialValues={[[boardAtom, board]]}>
      <main style={{ width: 760, padding: 24 }}>
        <MarkdownView text={docs[doc]} code={doc === "code"} />
      </main>
    </RegistryProvider>,
  )
