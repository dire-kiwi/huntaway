export const DEFAULT_PORT = 7879
export const CONFIG_FOLDER = "huntaway-effect"

export const expandHome = (path: string, home: string): string => (path === "~" ? home : path.startsWith("~/") ? `${home}${path.slice(1)}` : path)

export const dataDirFor = (options: {
  readonly envDataDir: string | null
  readonly configDataDir: string | null
  readonly home: string
  readonly xdgDataHome: string | null
}): string => {
  if (options.envDataDir) return options.envDataDir
  if (options.configDataDir) return expandHome(options.configDataDir, options.home)
  return `${options.xdgDataHome || `${options.home}/.local/share`}/${CONFIG_FOLDER}`
}

export const configDirFor = (options: { readonly envDir: string | null; readonly appData: string }): string =>
  options.envDir || `${options.appData}/${CONFIG_FOLDER}`
