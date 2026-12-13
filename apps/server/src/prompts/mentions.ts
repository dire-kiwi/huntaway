export const mentionedProject = (word: string, project: { readonly name: string; readonly repo_path: string }, board: string | null): string =>
  `- ${word}: project "${project.name}"${board !== null ? ` on profile ${board}'s board` : ""} (repository ${project.repo_path})`

export const mentionedTask = (word: string, task: { readonly title: string; readonly status: string }, project: string | null, board: string | null): string =>
  `- ${word}: task "${task.title}"${project !== null ? ` in project "${project}"` : ""}${board !== null ? ` on profile ${board}'s board` : ""} (${task.status.replaceAll("_", " ")})`

export const mentionsNote = (lines: ReadonlyArray<string>): string => (lines.length === 0 ? "" : `\n\n[Mentions, from the board:\n${lines.join("\n")}]`)
