#!/usr/bin/env bash
# Makes what the compare view's screens of ui-cases.json show (HE-141, R7.14): three tasks of the seeded project (TES)
# made from one prompt ("fanout"), each with its own model and a worktree with its own commit: two change the same
# file differently, the third adds another and leaves a change uncommitted. Run on a fresh seeded server:
#
#   scripts/test-server.sh --seed --demo --no-agents > $TMPDIR/compare-env
#   tests/parity/ui-seed-compare.sh $TMPDIR/compare-env
#
# No agent runs: the worktrees are made with git.setupWorktree, and the files written here.
set -euo pipefail

env=${1:?usage: ui-seed-compare.sh <test-server env file>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }
. "$env"
project=${HUNTAWAY_TEST_PROJECT:?the server was not started with --seed}
repo=${HUNTAWAY_TEST_REPO:?the server was not started with --seed}
in_git() {
  local dir=$1
  shift
  git -C "$dir" -c user.name=t -c user.email=t@t "$@"
}

# On the project's main branch first: the file they change.
mkdir -p "$repo/src"
printf '// Greets.\nexport function greet(name: string): string {\n  return "Hello " + name\n}\n' > "$repo/src/greet.ts"
in_git "$repo" add -A
in_git "$repo" commit -qm "The greeting"

# Titles given, so the server asks no model for one.
task() {
  rpc tasks.create "{\"task\":{\"project_id\":\"$project\",\"title\":\"Greet in French\",\"description\":\"Make the greeting French.\",\"model\":\"$1\",\"fanout_id\":\"seedcompare\",\"use_worktree\":true}}" | field id
}
worktree() { rpc git.setupWorktree "{\"id\":\"$1\"}" | field worktree_path; }

one=$(task opus)
two=$(task sonnet)
three=$(task haiku)

wt=$(worktree "$one")
printf '// Greets.\nexport function greet(name: string): string {\n  return `Bonjour ${name}`\n}\n' > "$wt/src/greet.ts"
in_git "$wt" commit -qam "Bonjour"

wt=$(worktree "$two")
printf '// Greets, in French.\nexport function greet(name: string): string {\n  return "Bonjour " + name + " !"\n}\n\nexport const salut = (name: string) => "Salut " + name\n' > "$wt/src/greet.ts"
in_git "$wt" commit -qam "Bonjour and salut"

wt=$(worktree "$three")
printf '// Greets.\nexport function greet(name: string, lang = "fr"): string {\n  return (lang === "fr" ? "Bonjour " : "Hello ") + name\n}\n' > "$wt/src/greet.ts"
printf 'export const LANGS = ["fr", "en"] as const\n' > "$wt/src/langs.ts"
in_git "$wt" add -A
in_git "$wt" commit -qm "A language to greet in"
printf '# Test repo\n\nGreets in French.\n' > "$wt/README.md"
echo "TES-1 $one, TES-2 $two, TES-3 $three"
