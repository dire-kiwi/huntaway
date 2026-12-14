export const SOCKET = "tmux.sock"
export const MAX_SOCKET_PATH = 103
export const socketPath = (dataDir: string): string => `${dataDir.endsWith("/") ? dataDir.slice(0, -1) : dataDir}/${SOCKET}`
export const serverArgs = (socket: string): ReadonlyArray<string> => ["-S", socket]
export const socketProblem = (socket: string): string | null =>
  new TextEncoder().encode(socket).length > MAX_SOCKET_PATH
    ? `the data folder's path is too long for tmux's socket (${socket}): terminals need a shorter one`
    : null
export const sessionName = (task: string, tool: string | null): string => (tool === null ? `ia-${task}` : `ia-${task}~${tool}`)
export const target = (task: string, tool: string | null): string => `=${sessionName(task, tool)}`
export const parseSession = (name: string): { readonly task: string; readonly tool: string | null } | null => {
  if (!name.startsWith("ia-")) return null
  const rest = name.slice(3)
  const at = rest.indexOf("~")
  const task = at === -1 ? rest : rest.slice(0, at)
  return task === "" ? null : { task, tool: at === -1 ? null : rest.slice(at + 1) }
}
export const parseSessions = (out: string): ReadonlyArray<{ readonly name: string; readonly attached: number }> =>
  out.split("\n").flatMap((line) => {
    const at = line.lastIndexOf(" ")
    if (at < 0) return []
    const attached = Number.parseInt(line.slice(at + 1), 10)
    return [{ name: line.slice(0, at), attached: Number.isNaN(attached) ? 0 : attached }]
  })
export const tmuxEnv = (agentEnv: Readonly<Record<string, string | undefined>>): Record<string, string | undefined> => ({
  ...agentEnv,
  TMUX: undefined,
  TMUX_PANE: undefined,
  TERM: "xterm-256color",
  COLORTERM: "truecolor",
  TERM_PROGRAM: "huntaway",
})
export const TOOL_WRAPPER = `"\${SHELL:-/bin/sh}" -lc "$IA_TOOL_COMMAND"; s=$?; [ "$s" -eq 0 ] || { printf '\\n%s exited with status %d. Press Enter to close.' "$IA_TOOL_NAME" "$s"; read -r _; }`
export const size = (value: string | undefined, otherwise: number): number => {
  const n = value !== undefined && /^\d+$/.test(value) ? Number(value) : Number.NaN
  return n >= 2 && n <= 1000 ? n : otherwise
}
export const resize = (cols: number, rows: number): { readonly cols: number; readonly rows: number } | null =>
  Number.isInteger(cols) && Number.isInteger(rows) && cols > 1 && rows > 1 && cols <= 65535 && rows <= 65535
    ? { cols: Math.min(cols, 1000), rows: Math.min(rows, 1000) }
    : null
