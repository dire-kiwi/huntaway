#!/usr/bin/env bash
# Makes what the Changes and Code tabs' screens of ui-cases.json show (HE-141, G4.1, G4.2), on a fresh seeded server
# (scripts/test-server.sh --seed --demo --no-agents): the seeded project's repository (TES) gets three source files on
# main; task TES-1 "Change things" gets a worktree with a commit on its branch (a changed helper and README, a new
# file), a staged change, an unstaged one and an untracked file; TES-2 "A big change" a commit of one file of 1,200
# lines, for a large diff scrolled.
#
#   scripts/test-server.sh --seed --demo --no-agents > $TMPDIR/code-env
#   tests/parity/ui-seed-code.sh $TMPDIR/code-env
#
# No agent runs: the worktrees are made with git.setupWorktree, and the files written here.
set -euo pipefail

env=${1:?usage: ui-seed-code.sh <test-server env file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }
. "$env"
project=${HUNTAWAY_TEST_PROJECT:?the server was not started with --seed}
repo=${HUNTAWAY_TEST_REPO:?the server was not started with --seed}

# Titles given, so the server asks no model for one.
task() { rpc tasks.create "{\"task\":{\"project_id\":\"$project\",\"title\":\"$1\",\"description\":\"$2\"}}" | field id; }
worktree() { rpc git.setupWorktree "{\"id\":\"$1\"}" | field worktree_path; }
in_git() {
  local dir=$1
  shift
  git -C "$dir" -c user.name=t -c user.email=t@t "$@"
}

# On the project's main branch first: the files the task changes.
mkdir -p "$repo/src/lib"
cat > "$repo/src/util.ts" << 'EOF'
// Helpers for the main program.
export function helper(x: string): string {
  return x.trim()
}

export const twice = (n: number) => n * 2
EOF
cat > "$repo/src/main.ts" << 'EOF'
import { helper, twice } from "./util"

const name = helper("  world ")
console.log(`hello ${name}`, twice(21))
EOF
printf '/// Adds two numbers.\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n' > "$repo/src/lib/math.rs"
in_git "$repo" add -A
in_git "$repo" commit -qm "The sources"

one=$(task "Change things" "Edit the files")
wt=$(worktree "$one")
# Committed on the task's branch: a changed helper and README, a new file.
cat > "$wt/src/util.ts" << 'EOF'
// Helpers for the main program.
export function helper(x: string): string {
  return x.trim().toLowerCase()
}

export const twice = (n: number) => n * 2
export const thrice = (n: number) => n * 3
EOF
printf '# Test repo\n\nOne more line.\n' > "$wt/README.md"
printf 'export const version = "1.0.0"\n' > "$wt/src/version.ts"
in_git "$wt" add -A
in_git "$wt" commit -qm "Change the helper"
# Staged: a change to math.rs.
printf '/// Adds two numbers.\npub fn add(a: i32, b: i32) -> i32 {\n    a.wrapping_add(b)\n}\n' > "$wt/src/lib/math.rs"
in_git "$wt" add src/lib/math.rs
# Unstaged: main.ts.
cat > "$wt/src/main.ts" << 'EOF'
import { helper, thrice, twice } from "./util"

const name = helper("  World ")
console.log(`hello ${name}`, twice(21), thrice(14))
EOF
# Untracked.
printf 'Notes for later.\n' > "$wt/notes.txt"

two=$(task "A big change" "One big file")
wt=$(worktree "$two")
node -e '
const out = ["// A long file, for a large diff."]
for (let i = 1; i <= 1200; i++) out.push(`export const value${i} = ${i} * 2 // line ${i}`)
require("fs").writeFileSync(process.argv[1], out.join("\n") + "\n")
' "$wt/big.ts"
printf '# Test repo\n\nA big file.\n' > "$wt/README.md"
in_git "$wt" add -A
in_git "$wt" commit -qm "A big file"
echo "TES-1 $one, TES-2 $two"
