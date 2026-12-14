export const checkEntries = (listing: string): string | null => {
  let top: string | null = null
  for (const name of listing.split("\n").filter(Boolean)) {
    const parts = name.split("/").filter((p, i) => p !== "" && !(i > 0 && p === "."))
    const first = parts[0]
    if (name.startsWith("/") || first === undefined || first === "." || first === ".." || parts.slice(1).includes(".."))
      return `it has an entry outside its folder: ${name}`
    if (top !== null && top !== first) return `it has more than one top folder (${top} and ${first})`
    top = first
  }
  return top === null ? "it's empty" : null
}

export const checkTypes = (listing: string): string | null => {
  const odd = listing.split("\n").find((line) => line !== "" && !line.startsWith("-") && !line.startsWith("d"))
  return odd === undefined ? null : `it has an entry that isn't a file or a folder: ${odd}`
}

export const RELEASE_FILES: ReadonlyArray<string> = ["huntaway", "ia-shim", "ui/index.html"]
export const printsVersion = (stdout: string, version: string) => stdout.split(/\s+/).some((w) => (w.startsWith("v") ? w.slice(1) : w) === version)
