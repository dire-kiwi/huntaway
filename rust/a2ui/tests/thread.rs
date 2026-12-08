//! A thread's surfaces and the check of a reply, through the Rust Express parser: the cases of
//! packages/a2ui/test/thread.test.ts, and those of board.test.ts and rules.test.ts that parse Express.

use huntaway_a2ui::thread::{
    BlockView, CheckResult, NOT_A_BLOCK, SurfaceView, ThreadEntry, ThreadSurfaces, board_check,
    check,
};
use serde_json::json;

fn block(key: &str, source: &str) -> ThreadEntry {
    ThreadEntry::Block {
        key: key.into(),
        source: source.into(),
    }
}

fn action(key: &str, surface: &str) -> ThreadEntry {
    ThreadEntry::Action {
        key: key.into(),
        surface_id: surface.into(),
    }
}

const PICK: &str = "surface(\"pick\")\nroot = Button(Text(\"A\"), action=Event(\"a\", {n: 1}))";

fn pick() -> ThreadEntry {
    block("m1@0", PICK)
}

fn update() -> ThreadEntry {
    block(
        "m3@0",
        "surface(\"pick\", update=true)\nroot = Text(\"Picked A\")",
    )
}

fn drawn(surfaces: &[(&str, bool, bool)], superseded: bool, removed: bool) -> Option<BlockView> {
    Some(BlockView::Drawn {
        surfaces: surfaces
            .iter()
            .map(|(id, answered, sending)| SurfaceView {
                id: id.to_string(),
                answered: *answered,
                sending: *sending,
            })
            .collect(),
        superseded,
        removed,
    })
}

fn surface_ids(view: Option<BlockView>) -> Vec<String> {
    match view {
        Some(BlockView::Drawn { surfaces, .. }) => surfaces.into_iter().map(|s| s.id).collect(),
        other => panic!("not drawn: {other:?}"),
    }
}

fn failed(view: &Option<BlockView>) -> bool {
    matches!(view, Some(BlockView::Failed { .. }))
}

// thread.test.ts

#[test]
fn draws_a_blocks_surface_and_counts_the_change() {
    let mut t = ThreadSurfaces::basic();
    let v0 = t.version();
    assert!(t.sync(&[pick()]));
    assert!(!t.sync(&[pick()]));
    assert_eq!(t.version(), v0 + 1);
    assert_eq!(
        t.block("m1@0"),
        drawn(&[("pick", false, false)], false, false)
    );
    assert!(t.surface("pick").is_some());
}

#[test]
fn locks_a_surface_once_the_thread_has_the_click_and_unlocks_it_with_the_agents_update() {
    let mut t = ThreadSurfaces::basic();
    t.sync(&[pick()]);
    t.set_sending("pick", true);
    assert_eq!(
        t.block("m1@0"),
        drawn(&[("pick", false, true)], false, false)
    );
    t.sync(&[pick(), action("m2#0", "pick")]);
    assert_eq!(
        t.block("m1@0"),
        drawn(&[("pick", true, false)], false, false)
    );
    t.sync(&[pick(), action("m2#0", "pick"), update()]);
    // The earlier copy was updated below; the update is live.
    assert_eq!(t.block("m1@0"), drawn(&[], true, false));
    assert_eq!(
        t.block("m3@0"),
        drawn(&[("pick", false, false)], false, false)
    );
}

#[test]
fn a_surface_deleted_by_a_later_block_shows_as_removed() {
    let mut t = ThreadSurfaces::basic();
    let gone = block("m3@0", "deleteSurface(\"pick\")");
    t.sync(&[pick(), action("m2#0", "pick"), gone.clone()]);
    assert!(t.surface("pick").is_none());
    assert_eq!(t.block("m1@0"), drawn(&[], false, true));
    assert_eq!(t.block("m3@0"), drawn(&[], false, false));
    // Drawn again from scratch later: the first copy now says it was updated below, and the new one is live and open.
    t.sync(&[pick(), action("m2#0", "pick"), gone, block("m4@0", PICK)]);
    assert_eq!(t.block("m1@0"), drawn(&[], true, false));
    assert_eq!(t.block("m3@0"), drawn(&[], false, false));
    assert_eq!(
        t.block("m4@0"),
        drawn(&[("pick", false, false)], false, false)
    );
}

#[test]
fn gives_a_block_that_doesnt_draw_its_error_and_the_rest_still_draw() {
    let mut t = ThreadSurfaces::basic();
    t.sync(&[
        block("m1@0", "root = Nope(\"x\")"),
        block("m2@0", "root = Text(\"ok\")"),
    ]);
    assert_eq!(
        t.block("m1@0"),
        Some(BlockView::Failed {
            error: "Component 'Nope' is not defined in the catalog.".into(),
            missing: None
        })
    );
    assert_eq!(surface_ids(t.block("m2@0")), vec!["reply-m2@0"]);
    // An update of a surface the thread hasn't drawn.
    t.sync(&[update()]);
    assert!(failed(&t.block("m3@0")));
}

#[test]
fn rebuilds_when_an_earlier_entry_changes() {
    let mut t = ThreadSurfaces::basic();
    t.sync(&[pick(), update()]);
    t.sync(&[block("m0@0", "root = Text(\"older\")"), pick(), update()]);
    assert!(!failed(&t.block("m0@0")));
    assert_eq!(surface_ids(t.block("m3@0")), vec!["pick"]);
}

#[test]
fn unlocks_a_surface_the_agent_draws_again_even_when_the_click_never_reached_the_thread() {
    let mut t = ThreadSurfaces::basic();
    t.sync(&[pick()]);
    t.set_sending("pick", true);
    t.sync(&[pick(), update()]);
    assert_eq!(
        t.block("m3@0"),
        drawn(&[("pick", false, false)], false, false)
    );
}

#[test]
fn names_the_surface_an_update_cant_find() {
    let mut t = ThreadSurfaces::basic();
    t.sync(&[update()]);
    assert_eq!(
        t.block("m3@0"),
        Some(BlockView::Failed {
            error: "Surface not found for message: pick".into(),
            missing: Some("pick".into())
        })
    );
    t.sync(&[block("m4@0", "root = Nope(\"x\")")]);
    assert!(matches!(
        t.block("m4@0"),
        Some(BlockView::Failed { missing: None, .. })
    ));
}

#[test]
fn keeps_what_the_user_typed_and_a_click_on_its_way_when_an_older_page_rebuilds_the_surfaces() {
    let mut t = ThreadSurfaces::basic();
    let form = block(
        "m5@0",
        "surface(\"f\")\n$/form/title = \"A\"\nroot = TextField(\"Title\", $/form/title)",
    );
    t.sync(std::slice::from_ref(&form));
    t.surface_mut("f")
        .unwrap()
        .set("/form/title", Some(json!("typed by user")))
        .unwrap();
    t.set_sending("f", true);
    // An older page comes in with a block and a click of its own.
    t.sync(&[pick(), action("m2#0", "pick"), form]);
    assert_eq!(
        t.surface("f").unwrap().get("/form/title"),
        Some(&json!("typed by user"))
    );
    assert_eq!(t.block("m5@0"), drawn(&[("f", false, true)], false, false));
    // A changed block draws as it now says.
    t.sync(&[block(
        "m5@0",
        "surface(\"f\")\n$/form/title = \"B\"\nroot = TextField(\"Title\", $/form/title)",
    )]);
    assert_eq!(
        t.surface("f").unwrap().get("/form/title"),
        Some(&json!("B"))
    );
}

// board.test.ts

const CHOICE: &str = "surface(\"approach\")\nroot = Choice(\"Which approach?\", [{label: \"Small\", value: \"small\"}, {label: \"Big\", value: \"big\"}], event=\"pick\")";
const CONFIRM: &str =
    "surface(\"go\")\nroot = Confirm(\"Merge it?\", detail=\"Its checks passed.\")";

fn ok(surfaces: &[&str], blocks: usize) -> CheckResult {
    CheckResult::Ok {
        ok: true,
        blocks,
        surfaces: surfaces.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn the_boards_macros_check_and_a_wrong_call_doesnt() {
    assert_eq!(
        board_check(&format!("<a2ui>\n{CHOICE}\n</a2ui>"), &[]),
        ok(&["approach"], 1)
    );
    assert_eq!(
        board_check(&format!("<a2ui>\n{CONFIRM}\n</a2ui>"), &[]),
        ok(&["go"], 1)
    );
    assert!(matches!(
        board_check("<a2ui>\nroot = Choice(\"No options\")\n</a2ui>", &[]),
        CheckResult::Failed { .. }
    ));
}

#[test]
fn the_boards_macros_draw_as_basic_components() {
    let mut t = ThreadSurfaces::board();
    t.sync(&[block("m1@0", CHOICE), block("m2@0", CONFIRM)]);
    assert_eq!(surface_ids(t.block("m1@0")), vec!["approach"]);
    assert_eq!(surface_ids(t.block("m2@0")), vec!["go"]);
    assert_eq!(t.surface("approach").unwrap().components["root"].ty, "Card");
}

#[test]
fn a_choice_drawn_again_starts_with_no_pick() {
    let mut t = ThreadSurfaces::board();
    let first = block(
        "m1@0",
        "surface(\"c\")\nroot = Choice(\"First?\", [{label: \"Small\", value: \"small\"}], event=\"approach\")",
    );
    t.sync(std::slice::from_ref(&first));
    t.surface_mut("c")
        .unwrap()
        .set("/choice/root", Some(json!(["small"])))
        .unwrap();
    let again = block(
        "m3@0",
        "surface(\"c\", update=true)\nroot = Choice(\"Second?\", [{label: \"Yes\", value: \"yes\"}, {label: \"No\", value: \"no\"}], event=\"second\")",
    );
    t.sync(&[first.clone(), action("m2#0", "c"), again.clone()]);
    assert_eq!(surface_ids(t.block("m3@0")), vec!["c"]);
    assert_eq!(t.surface("c").unwrap().get("/choice/root"), None);
    // A pick in the new one is kept when an older page rebuilds the surfaces.
    t.surface_mut("c")
        .unwrap()
        .set("/choice/root", Some(json!(["yes"])))
        .unwrap();
    t.sync(&[
        block("m0@0", "root = Text(\"older\")"),
        first,
        action("m2#0", "c"),
        again,
    ]);
    assert_eq!(
        t.surface("c").unwrap().get("/choice/root"),
        Some(&json!(["yes"]))
    );
}

// rules.test.ts

#[test]
fn check_passes_a_good_reply_and_names_its_surfaces() {
    let reply = "Pick:\n<a2ui>\nsurface(\"pick\")\nroot = Button(Text(\"Go\"), action=Event(\"go\"))\n</a2ui>";
    assert_eq!(check(reply, ThreadSurfaces::basic(), &[]), ok(&["pick"], 1));
}

#[test]
fn check_says_whats_wrong_with_a_bad_block() {
    let CheckResult::Failed { error, .. } = check(
        "<a2ui>\nroot = Nope(\"x\")\n</a2ui>",
        ThreadSurfaces::basic(),
        &[],
    ) else {
        panic!()
    };
    assert!(error.contains("Nope"));
}

#[test]
fn check_refuses_an_unclosed_block() {
    assert_eq!(
        check("<a2ui>\nroot = Text(\"x\")", ThreadSurfaces::basic(), &[]),
        CheckResult::Failed {
            ok: false,
            block: 1,
            error: "The block has no closing </a2ui> line.".into()
        }
    );
}

#[test]
fn check_takes_bare_express_as_one_block() {
    assert_eq!(
        check("root = Text(\"x\")", ThreadSurfaces::basic(), &[]),
        ok(&["reply-block-0"], 1)
    );
}

#[test]
fn check_checks_an_update_against_the_threads_earlier_blocks() {
    let first = vec!["surface(\"pick\")\nroot = Text(\"a\")".to_string()];
    assert_eq!(
        check(
            "<a2ui>\nsurface(\"pick\", update=true)\nroot = Text(\"b\")\n</a2ui>",
            ThreadSurfaces::basic(),
            &first
        ),
        ok(&["pick"], 1)
    );
    assert!(matches!(
        check(
            "<a2ui>\nsurface(\"pick\")\nroot = Text(\"b\")\n</a2ui>",
            ThreadSurfaces::basic(),
            &first
        ),
        CheckResult::Failed { .. }
    ));
}

#[test]
fn check_gives_each_block_that_names_no_surface_its_own() {
    let unnamed = "<a2ui>\nroot = Text(\"Hi\")\n</a2ui>";
    assert!(matches!(
        check(
            &format!("{unnamed}\nand\n{unnamed}"),
            ThreadSurfaces::basic(),
            &[]
        ),
        CheckResult::Ok { blocks: 2, .. }
    ));
    assert!(matches!(
        check(
            unnamed,
            ThreadSurfaces::basic(),
            &["root = Text(\"earlier\")".to_string()]
        ),
        CheckResult::Ok { .. }
    ));
    // An update of the fallback name isn't a surface the board drew.
    assert!(matches!(
        check(
            "<a2ui>\nsurface(\"reply\", update=true)\nroot = Text(\"x\")\n</a2ui>",
            ThreadSurfaces::basic(),
            &["root = Text(\"earlier\")".to_string()]
        ),
        CheckResult::Failed { .. }
    ));
}

#[test]
fn check_fails_a_reply_whose_a2ui_the_board_shows_as_text() {
    let not = CheckResult::Failed {
        ok: false,
        block: 1,
        error: NOT_A_BLOCK.into(),
    };
    assert_eq!(
        check(
            "Here: <a2ui>\nroot = Nope()\n</a2ui>",
            ThreadSurfaces::basic(),
            &[]
        ),
        not
    );
    assert_eq!(
        check(
            "```\n<a2ui>\nroot = Nope()\n</a2ui>\n```",
            ThreadSurfaces::basic(),
            &[]
        ),
        not
    );
}

/// Blocks no one writes on purpose, which an agent's check or reply must not end the process with.
#[test]
fn a_block_nested_too_deep_fails_instead_of_running_out_of_stack() {
    let failed = |source: &str, says: &str| match board_check(source, &[]) {
        CheckResult::Failed { error, .. } => {
            assert!(error.contains(says), "{error}");
        }
        ok => panic!("{ok:?}"),
    };
    let deep = "nested more than 100 levels deep";
    for (open, close) in [
        ("[", "]"),
        ("{a: ", "}"),
        ("Column(", ")"),
        ("?a(", ")"),
        ("f(x=", ")"),
    ] {
        let n = 6000;
        failed(
            &format!("root = {}1{}", open.repeat(n), close.repeat(n)),
            deep,
        );
        // Not closed either.
        failed(&format!("root = {}", open.repeat(n)), deep);
    }
    // Through its variables.
    let mut chain = String::from("root = Text(\"x\")\n$/a = v0\n");
    for i in 0..6000 {
        chain.push_str(&format!("v{i} = [v{}]\n", i + 1));
    }
    chain.push_str("v6000 = 1\n");
    failed(&chain, deep);
    // Extensions that hold themselves.
    failed(
        "surface(\"s\", extensions=a)\na = {x: a}\nroot = Text(\"x\")",
        deep,
    );
    // A data path.
    let path = "/a".repeat(6000);
    failed(&format!("root = Text(\"x\")\n${path} = 1"), deep);
    failed(
        &format!("surface(\"s\")\nroot = Text(\"x\")\nsurface(\"s\", update=true)\n${path} = 1"),
        deep,
    );
    // Components one in another, each its own statement: the processor's own limit.
    let mut rows = String::from("root = Column([c0])\n");
    for i in 0..3000 {
        rows.push_str(&format!("c{i} = Column([c{}])\n", i + 1));
    }
    rows.push_str("c3000 = Text(\"x\")\n");
    failed(&rows, "recursion limit");
}

/// Data may nest 50 levels, as A2UI's own processor says: the compiler's limit is past that.
#[test]
fn a_block_nested_as_deep_as_a2ui_takes_is_drawn() {
    let check = |n: usize| {
        let (open, close) = ("[".repeat(n), "]".repeat(n));
        board_check(&format!("root = Text(\"x\")\n$/a = {open}1{close}"), &[])
    };
    let got = check(40);
    assert!(matches!(got, CheckResult::Ok { .. }), "{got:?}");
    match check(99) {
        CheckResult::Failed { error, .. } => {
            assert_eq!(error, "Global recursion limit exceeded: Depth > 50");
        }
        ok => panic!("{ok:?}"),
    }
}
