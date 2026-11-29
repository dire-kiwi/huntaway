// HE-141 (G1.3), for development only (apps/web/dev/markdown.html, which `vp dev` serves and the build doesn't): the
// thread's MarkdownView drawing a fixture of rust/markdown, on a board that has the tasks the fixtures' keys name, for
// scripts/ui-compare.mjs to compare with the GPUI renderer's page (rust/web's ?page=markdown). ?doc=prose|code|more.
import { RegistryContext, scheduleTask } from "@effect/atom-react"
import { boardAtom, emptyBoard, type Board, type HostProfile, type HostProject, type HostTask } from "@huntaway/client"
import { HostId, ProfileId, ProjectId, TaskId } from "@huntaway/contracts"
import { AtomRegistry } from "effect/reactivity"
import { createRoot } from "react-dom/client"
import { profile as wireProfile, project as wireProject, task as wireTask } from "../../../../packages/client/test/fixtures"
import code from "../../../../rust/markdown/fixtures/code.md?raw"
import more from "../../../../rust/markdown/fixtures/more.md?raw"
import prose from "../../../../rust/markdown/fixtures/prose.md?raw"
import { MarkdownView } from "../components/task/thread/MarkdownView"

const params = new URLSearchParams(window.location.search)
const docs = { prose, code, more }
const asked = params.get("doc")
const doc = asked === "code" || asked === "more" ? asked : "prose"

// The tasks the fixtures' keys name: HE-12 on this profile, SD-3 on the profile "work".
const onH = { host_id: HostId.make("h1") }
const profile = (id: string, name: string): HostProfile => Object.assign(wireProfile({ id: ProfileId.make(id), name }), onH)
const project = (id: string, profileId: string, key: string): HostProject =>
  Object.assign(wireProject({ id: ProjectId.make(id), profile_id: ProfileId.make(profileId), key }), onH)
const task = (id: string, projectId: string, profileId: string, number: number, title: string): HostTask =>
  Object.assign(wireTask({ id: TaskId.make(id), project_id: ProjectId.make(projectId), profile_id: ProfileId.make(profileId), number, title }), onH)
const board: Board = {
  ...emptyBoard,
  profiles: [profile("p1", "personal"), profile("p2", "work")],
  projects: [project("pr1", "p1", "HE"), project("pr2", "p2", "SD")],
  tasks: { t1: task("t1", "pr1", "p1", 12, "Port the board"), t2: task("t2", "pr2", "p2", 3, "Ship it") },
}
const registry = AtomRegistry.make({ scheduleTask, initialValues: [[boardAtom, board]] })

const root = document.getElementById("root")
if (root)
  createRoot(root).render(
    <RegistryContext.Provider value={registry}>
      <main style={{ width: 760, padding: 24 }}>
        <MarkdownView text={docs[doc]} code={doc === "code"} />
      </main>
    </RegistryContext.Provider>,
  )
