//! `approval-hook '<rules json>'`: [`huntaway_hooks::main`] for it, as `huntaway approval-hook …` runs it
//! (apps/server/src/hooks/approval-hook.ts).

fn main() {
    huntaway_hooks::main("approval-hook");
}
