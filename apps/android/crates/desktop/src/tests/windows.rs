//! More windows, the zoom, and this computer's board on the connect screen.

use huntaway_client::logic::kanban::Scope;

use super::*;
use crate::local::said::Step;
use crate::windows::At;

fn keys(rt: &mut Runtime<State>, c: char, shift: bool) {
    press(rt, Key::Command(c), Mods { cmd: true, ctrl: true, shift, ..Mods::NONE });
}

fn menu(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = middle(rt, key);
    menu_at(rt, x, y);
}

#[test]
fn a_profile_and_a_project_open_in_a_window_of_their_own() {
    let mut rt = app("board");
    menu(&mut rt, "profile/Work");
    click(&mut rt, "window");
    let host = rt.state.board.projects[0].host_id.clone();
    menu(&mut rt, &format!("project/{host}/p-he"));
    click(&mut rt, "window");
    keys(&mut rt, 'n', true);
    let project = At::new("Work", Scope::Project { host, id: "p-he".into() });
    assert_eq!(rt.state.windows.asked, [Some(At::new("Work", Scope::Profile("Work".into()))), Some(project), None]);
    assert_eq!(rt.state.over, None);
}

#[test]
fn everything_is_larger_or_smaller_with_the_keys_a_browser_has() {
    let mut rt = app("board");
    let width = |rt: &Runtime<State>| element(rt, "sidebar").rect;
    let before = width(&rt);
    keys(&mut rt, '=', false);
    assert_eq!(rt.state.prefs.zoom, 1);
    assert!((rt.zoom() - 1.2).abs() < 1e-6);
    assert!((width(&rt)[3] * 1.2 - before[3]).abs() < 1.0, "the window has room for less: {before:?} {:?}", width(&rt));
    keys(&mut rt, '-', false);
    keys(&mut rt, '-', false);
    assert_eq!(rt.state.prefs.zoom, -1);
    keys(&mut rt, '0', false);
    assert_eq!((rt.state.prefs.zoom, width(&rt)), (0, before));
}

#[test]
fn a_server_that_did_not_start_can_be_left_for_another_board() {
    let mut rt = app("local-failed");
    assert!(shows(&rt, "Huntaway couldn't start") && shows(&rt, "Start without a backup"));
    click(&mut rt, "local/elsewhere");
    assert_eq!(rt.state.phase, Phase::Connect);

    crate::local::pretend(&mut rt.state, Some(Step::new("Looking for the server").more("on port 4100")));
    settle(&mut rt);
    assert!(shows(&rt, "Looking for the server…") && shows(&rt, "on port 4100"));
}
