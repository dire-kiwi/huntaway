export const tempFolder = (dir: string, shared: boolean): string =>
  `\n\nYour temp folder is ${dir} (\`$TMPDIR\` in your shell${shared ? ", shared with the task's agent" : ""}). ` +
  `Put scratch files, logs and test data there rather than directly in /tmp, which may be held in memory. ` +
  `Delete large ones (builds, caches, browser profiles) as soon as you're done with them. It's deleted once the task is done, so ` +
  `don't keep anything there that's needed after that.`
