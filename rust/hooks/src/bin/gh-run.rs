//! `gh-run <gh's arguments>`: [`huntaway_hooks::main`] for it, as `huntaway gh-run …` runs it
//! (apps/server/src/hooks/gh-run.ts).

fn main() {
    huntaway_hooks::main("gh-run");
}
