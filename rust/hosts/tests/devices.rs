//! Paired devices (apps/server/src/hosts/Devices.test.ts, HE-91): pairing mode's PIN, its tries and its end; tokens
//! kept as hashes; unpairing.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use huntaway_board::Areas;
use huntaway_hosts::devices::Devices;
use huntaway_protocol::contracts::{PIN_DIGITS, PIN_TRIES, PIN_TTL_SECS};
use huntaway_protocol::errors::RpcError;

struct Board {
    devices: Arc<Devices>,
    db: Arc<huntaway_platform::db::Db>,
    now: Arc<AtomicI64>,
    _dir: tempfile::TempDir,
}

fn board() -> Board {
    let dir = tempfile::tempdir().unwrap();
    let areas = Areas::test(dir.path());
    let now = Arc::new(AtomicI64::new(1_800_000_000_000));
    let clock = now.clone();
    let devices = Arc::new(Devices::with_clock(
        areas.db.clone(),
        "host-1",
        "box",
        Arc::new(move || clock.load(Ordering::Relaxed)),
    ));
    Board {
        devices,
        db: areas.db.clone(),
        now,
        _dir: dir,
    }
}

fn tag<A>(r: Result<A, RpcError>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.tag(),
    }
}

/// A PIN that isn't `pin`.
fn other(pin: &str) -> &'static str {
    if pin == "000000" { "111111" } else { "000000" }
}

#[test]
fn pairs_one_phone_per_pin_keeps_its_token_as_a_hash_only_and_knows_the_token() {
    let b = board();
    let pairing = b.devices.start_pairing();
    assert_eq!(pairing.pin.len(), PIN_DIGITS as usize);
    assert!(pairing.pin.bytes().all(|c| c.is_ascii_digit()));
    assert_eq!(pairing.tries_left, PIN_TRIES);
    let paired = b.devices.pair(&pairing.pin, "  Pixel 8 ").unwrap();
    assert_eq!(paired.device.name, "Pixel 8");
    assert_eq!(
        (paired.host_id.as_str(), paired.host_name.as_str()),
        ("host-1", "box")
    );
    // The PIN is used up: pairing mode is off.
    assert_eq!(tag(b.devices.pair(&pairing.pin, "Another")), "Unavailable");
    let listed = b.devices.list(None);
    assert_eq!(
        listed
            .devices
            .iter()
            .map(|d| d.id.as_str())
            .collect::<Vec<_>>(),
        [paired.device.id.as_str()]
    );
    assert!(listed.pairing.is_none());
    let row =
        b.db.read(|c| huntaway_store::rows::device::get(c, &paired.device.id))
            .unwrap()
            .unwrap();
    assert_ne!(row.token_hash, paired.token);
    assert!(!row.name.contains(&paired.token));
    assert_eq!(row.token_hash.len(), 64);
    assert!(row.token_hash.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(
        b.devices.by_token(&paired.token),
        Some(paired.device.id.clone())
    );
    assert_eq!(b.devices.by_token(&format!("{}x", paired.token)), None);
    // Its use is noted, once a minute.
    let used =
        b.db.read(|c| huntaway_store::rows::device::get(c, &paired.device.id))
            .unwrap()
            .unwrap()
            .last_used_at;
    assert!(used.is_some());
}

#[test]
fn ends_pairing_mode_after_the_wrong_pins_it_takes_and_when_its_time_is_up() {
    let b = board();
    let pin = b.devices.start_pairing().pin;
    for _ in 1..PIN_TRIES {
        assert_eq!(tag(b.devices.pair(other(&pin), "x")), "Invalid");
    }
    assert_eq!(tag(b.devices.pair(other(&pin), "x")), "Unavailable");
    // Even the right PIN, now.
    assert_eq!(tag(b.devices.pair(&pin, "x")), "Unavailable");
    let again = b.devices.start_pairing();
    b.now.fetch_add(PIN_TTL_SECS * 1000, Ordering::Relaxed);
    assert_eq!(tag(b.devices.pair(&again.pin, "x")), "Unavailable");
    assert!(b.devices.list(None).pairing.is_none());
}

#[test]
fn a_new_pin_replaces_the_one_showing_and_stopping_pairing_ends_it() {
    let b = board();
    let first = b.devices.start_pairing();
    let second = b.devices.start_pairing();
    if first.pin != second.pin {
        assert_eq!(tag(b.devices.pair(&first.pin, "x")), "Invalid");
    }
    b.devices.stop_pairing();
    assert_eq!(tag(b.devices.pair(&second.pin, "x")), "Unavailable");
}

#[tokio::test]
async fn unpairing_refuses_the_token_from_then_on_and_ends_revoked() {
    let b = board();
    let pin = b.devices.start_pairing().pin;
    let paired = b.devices.pair(&pin, "Phone").unwrap();
    let devices = b.devices.clone();
    let id = paired.device.id.clone();
    let waiting = tokio::spawn(async move { devices.revoked(&id).await });
    tokio::task::yield_now().await;
    b.devices.revoke(&paired.device.id).unwrap();
    waiting.await.unwrap();
    assert_eq!(b.devices.by_token(&paired.token), None);
    assert_eq!(tag(b.devices.revoke(&paired.device.id)), "NotFound");
    assert!(b.devices.list(None).devices.is_empty());
    // Read again from the table, as a restart does: none.
    let restarted = Devices::new(b.db.clone(), "host-1", "box");
    assert_eq!(restarted.by_token(&paired.token), None);
}

#[test]
fn a_restart_knows_the_paired_tokens_and_ends_pairing_mode() {
    let b = board();
    let pin = b.devices.start_pairing().pin;
    let paired = b.devices.pair(&pin, "Phone").unwrap();
    b.devices.start_pairing();
    let restarted = Devices::new(b.db.clone(), "host-1", "box");
    assert_eq!(restarted.by_token(&paired.token), Some(paired.device.id));
    assert!(restarted.list(None).pairing.is_none());
}
