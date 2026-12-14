export interface StartLink {
  readonly provider: string
  readonly title: string
  readonly url: string
}

export interface StartFacts {
  readonly key: string
  readonly title: string
  readonly description: string
  readonly links: ReadonlyArray<StartLink>
  readonly instructions: string
  readonly text: string
  readonly command: boolean
}

const linksNote = (links: ReadonlyArray<StartLink>): string => {
  if (links.length === 0) return ""
  let s = "\nThis task is for:\n"
  for (const l of links) {
    const provider = l.provider === "asana" ? "Asana" : l.provider
    const title = l.title !== "" ? l.title : l.url
    s += `- ${provider} task: ${title} (${l.url})\n`
  }
  return s
}

export const startPrompt = (t: StartFacts): string => {
  let p = ""
  if (t.command) p += `${t.text}\n\n`
  p += `# ${t.key}: ${t.title}\n`
  if (t.description.trim() !== "") p += `\n${t.description.trim()}\n`
  p += linksNote(t.links)
  p += `\n---\n\n${t.instructions}\n`
  if (t.text !== "" && !t.command) p += `\n${t.text}\n`
  return p
}
