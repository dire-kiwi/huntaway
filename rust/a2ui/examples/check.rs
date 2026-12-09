//! `cargo run -p huntaway-a2ui --example check -- '<reply>'…`: what `a2ui_check` answers for each reply, alone.

fn main() {
    for reply in std::env::args().skip(1) {
        let result = huntaway_a2ui::thread::board_check(&reply, &[]);
        println!(
            "{reply:?} => {}",
            serde_json::to_string(&result).unwrap_or_default()
        );
    }
}
