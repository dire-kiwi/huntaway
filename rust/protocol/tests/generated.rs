//! The generated files (src/contracts, src/rpc, tests/registry, tests/fixtures/types.json and methods.json) are what
//! scripts/gen.mjs makes from packages/contracts now: a change to the contracts fails here until the script is run
//! again. Needs Node and the workspace's `pnpm install`; without them it says so and passes, since the fixtures and
//! the method table still hold what was generated last.

use std::path::Path;
use std::process::Command;

#[test]
fn the_generated_files_are_up_to_date() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if !root
        .join("packages/contracts/node_modules/effect/package.json")
        .is_file()
    {
        eprintln!("skipped: no packages/contracts/node_modules (run pnpm install)");
        return;
    }
    let out = match Command::new("node")
        .arg("rust/protocol/scripts/gen.mjs")
        .arg("--check")
        .current_dir(&root)
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            eprintln!("skipped: no node ({e})");
            return;
        }
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
