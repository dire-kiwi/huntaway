import { success, tasksByTitle } from "./harness.mjs"
import { routeSockets } from "./servers.mjs"

export async function demoBoard(server) {
  const [profile] = await server.rpc("profiles.list")
  const [project] = await server.rpc("projects.list", { profile_id: profile.id })
  return { project, tasks: await tasksByTitle(server, project) }
}

export const PLAN = "Plan a dark mode for the demo site"
export const DIAGRAM = "How a task moves across the board"

export const planDocument = (content, { open = false, versions = null, version = 1 } = {}) => {
  const at = new Date().toISOString()
  return {
    label: "plan",
    file: "plan.html",
    versions: versions ?? [{ version: 1, open, created_at: at, updated_at: at, size: content.length }],
    version,
    content,
  }
}

export async function routeDocuments(page, server, task, { document, hold } = {}) {
  const sent = []
  const { push } = await routeSockets(page, {
    handle: (r) => {
      if (r.tag === "tasks.document" && r.payload.id === task.id && document) {
        const doc = document(r.payload)
        if (doc !== undefined) return success(doc)
      }
      if (r.tag === "tasks.send" && r.payload.id === task.id) {
        sent.push(r.payload.text)
        return Promise.resolve(hold?.()).then(async () => success(await server.rpc("tasks.get", { id: task.id })))
      }
      return undefined
    },
  })
  return { sent, push }
}

export const docFrame = (page) => page.frames().find((f) => f !== page.mainFrame() && f.parentFrame() === page.mainFrame())
