import type { Project, Task } from "@huntaway/contracts"
import { slugify } from "../../platform/slug.ts"

export const folderName = (project: Pick<Project, "key" | "former_keys">, task: Pick<Task, "branch" | "title" | "number" | "set_branch">): string => {
  const set = task.set_branch ?? null
  const branch = task.branch ?? set
  if (branch !== null) {
    for (const k of [project.key, ...project.former_keys]) {
      const prefix = `ia/${k.toLowerCase()}-`
      if (branch.startsWith(prefix)) {
        const fromBranch = branch.slice(prefix.length)
        if (fromBranch !== "" && !fromBranch.includes("/")) return fromBranch
        break
      }
    }
  }
  if (set !== null && branch === set && set.startsWith("ia/")) {
    const rest = set.slice("ia/".length)
    if (rest !== "" && !rest.includes("/")) return `${task.number}-${rest}`
  }
  const slug = slugify(task.title, 40)
  return slug === "" ? `${task.number}` : `${task.number}-${slug}`
}
