//! The board in a native window, for development: `cargo run -p huntaway-ui [-- <fixture.json>]`. It shows the
//! committed fixture (fixtures/demo-board.json) unless given another file in the same shape.

fn main() -> anyhow::Result<()> {
    let data = match std::env::args().nth(1) {
        Some(path) => std::fs::read_to_string(&path)?,
        None => huntaway_ui::DEMO_FIXTURE.to_string(),
    };
    let board = huntaway_ui::data::Fixture::parse(&data)?;
    gpui_platform::application()
        .with_assets(huntaway_ui::Assets)
        .run(move |cx| {
            huntaway_ui::open_board_window(cx, Some(board), None);
        });
    Ok(())
}
