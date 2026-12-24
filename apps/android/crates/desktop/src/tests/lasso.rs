use super::*;

fn ctrl(rt: &mut Runtime<State>, mods: Mods) {
    rt.physical_input(rune::PhysicalInput::Modifiers(mods));
}

/// Draws a line from one point to another with the left button held.
fn draw(rt: &mut Runtime<State>, path: &[(f32, f32)]) {
    rt.pointer_move(path[0].0, path[0].1);
    rt.pointer_down(path[0].0, path[0].1);
    rt.frame(1.0 / 60.0);
    for leg in path.windows(2) {
        for step in 1..=8 {
            let gone = step as f32 / 8.0;
            rt.pointer_move(leg[0].0 + (leg[1].0 - leg[0].0) * gone, leg[0].1 + (leg[1].1 - leg[0].1) * gone);
            rt.frame(1.0 / 60.0);
        }
    }
}

const HELD: Mods = Mods { cmd: true, ..Mods::NONE };

/// Beside two cards of a column, and the way round them.
fn round(rt: &Runtime<State>, id: &str) -> Vec<(f32, f32)> {
    let [x, y, w, h] = element(rt, &card(id)).rect;
    let (left, right) = (x - 11.0, x + w / 2.0);
    vec![(left, y + 4.0), (right, y + 4.0), (right, y + h - 4.0), (left, y + h - 4.0)]
}

#[test]
fn a_path_drawn_round_cards_picks_them() {
    let mut rt = app("board");
    let way = round(&rt, "t-177");
    ctrl(&mut rt, HELD);
    draw(&mut rt, &way);
    assert_eq!(rt.state.kanban.picked, [TaskRef { host: STUDIO.into(), id: "t-177".into() }], "as it is drawn");
    assert!(shown(&rt).iter().any(|e| e.key.as_deref() == Some("lasso")));
    let end = way[3];
    rt.pointer_up(end.0, end.1);
    ctrl(&mut rt, Mods::NONE);
    settle(&mut rt);
    assert!(shows(&rt, "1 task picked"));
    assert!(rt.state.kanban.lasso.is_none());

    // Shift keeps what was picked.
    let way = round(&rt, "t-178");
    ctrl(&mut rt, Mods { shift: true, ..HELD });
    draw(&mut rt, &way);
    rt.pointer_up(way[3].0, way[3].1);
    ctrl(&mut rt, Mods::NONE);
    settle(&mut rt);
    assert!(rt.state.kanban.picked.len() >= 2, "{:?}", rt.state.kanban.picked);
}

#[test]
fn a_drag_without_ctrl_draws_nothing() {
    let mut rt = app("board");
    let way = round(&rt, "t-177");
    draw(&mut rt, &way);
    assert!(rt.state.kanban.lasso.is_none());
    rt.pointer_up(way[3].0, way[3].1);
    settle(&mut rt);
    assert!(rt.state.kanban.picked.is_empty());
}

#[test]
fn a_board_with_no_profile_offers_to_make_one() {
    let mut rt = app("welcome");
    click(&mut rt, "welcome/profile");
    assert!(crate::settings::is_open(&rt.state, &crate::settings::Dialog::Profile));
    let rt = app("welcome-no-agents");
    assert!(shows(&rt, "This board doesn't run agents itself"));
    assert!(!shown(&rt).iter().any(|e| e.key.as_deref() == Some("welcome/profile")));
}

#[test]
fn a_rehearsal_says_that_it_is_one() {
    let rt = app("rehearsal");
    assert!(shows(&rt, "A read-only rehearsal of ~/.local/share/issue-agent, imported "));
    assert!(!shows(&app("board"), "read-only rehearsal"));
}
