//! Paired devices (apps/server/src/hosts/Devices.ts; HE-91; docs/plan/08-hosts.md, Paired devices). Pairing mode is a
//! PIN the board shows: one at a time, good for `PIN_TTL_SECS` and for one phone, and ended by `PIN_TRIES` wrong ones,
//! so a guesser on the network has 5 in a million. It lives in memory only: a restart ends it. A paired device's token
//! is kept as its SHA-256 only; the hashes of every paired device are in memory too (a `watch` channel), so a call with
//! a device's token reads no row, and whoever waits on a device's unpairing (its calls, its relayed sockets) sees it go.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    Device, DeviceList, PIN_DIGITS, PIN_TRIES, PIN_TTL_SECS, Paired, Pairing,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::device::{self as repo, DeviceRow};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::seal::now_ms;

/// How often a device's `last_used_at` is written, at most (ms).
const TOUCH_EVERY: i64 = 60_000;

/// Pairing mode while it is on: the PIN, when it ends (ms since the epoch), the wrong ones it takes still.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mode {
    pub pin: String,
    pub expires: i64,
    pub tries: i64,
}

/// What a PIN given to `public.pair` came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tried {
    Off,
    Wrong { left: i64 },
    Right,
}

/// A PIN as typed: its digits, with any spaces or dashes a phone's keyboard put between them dropped.
pub fn normal_pin(given: &str) -> String {
    given
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

/// Two secrets compared in constant time.
fn same(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    x.len() == y.len() && x.iter().zip(y).fold(0u8, |acc, (p, q)| acc | (p ^ q)) == 0
}

/// What a PIN given at `now` comes to in pairing `mode`, and the mode after it. One right PIN ends the mode.
pub fn try_pin(mode: Option<&Mode>, given: &str, now: i64) -> (Tried, Option<Mode>) {
    let Some(mode) = mode.filter(|m| m.expires > now) else {
        return (Tried::Off, None);
    };
    if same(&normal_pin(given), &mode.pin) {
        return (Tried::Right, None);
    }
    let left = mode.tries - 1;
    if left <= 0 {
        (Tried::Wrong { left: 0 }, None)
    } else {
        (
            Tried::Wrong { left },
            Some(Mode {
                tries: left,
                ..mode.clone()
            }),
        )
    }
}

/// A token's hash, as the table keeps it: SHA-256 as lower-case hex.
pub fn hash_of(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn shown(d: &DeviceRow) -> Device {
    Device {
        id: d.id.clone(),
        name: d.name.clone(),
        created_at: d.created_at.clone(),
        last_used_at: d.last_used_at.clone(),
    }
}

/// A time in ms as the board writes it (`DateTime.formatIso`).
fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(huntaway_store::columns::timestamp)
        .unwrap_or_default()
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system's random source");
    bytes
}

/// A number in `0..n`, uniform (rejection sampling over 64 random bits).
fn below(n: u64) -> u64 {
    let zone = u64::MAX - u64::MAX % n;
    loop {
        let v = u64::from_le_bytes(random_bytes::<8>());
        if v < zone {
            return v % n;
        }
    }
}

pub struct Devices {
    db: Arc<Db>,
    host_id: String,
    host_name: String,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    mode: Mutex<Option<Mode>>,
    /// Every paired device's token hash, and the device.
    tokens: watch::Sender<HashMap<String, String>>,
    /// When each device's `last_used_at` was last written here (ms).
    touched: Mutex<HashMap<String, i64>>,
}

impl Devices {
    pub fn new(db: Arc<Db>, host_id: &str, host_name: &str) -> Devices {
        Devices::with_clock(db, host_id, host_name, Arc::new(now_ms))
    }

    /// With the clock pairing mode and `last_used_at` go by (ms since the epoch).
    pub fn with_clock(
        db: Arc<Db>,
        host_id: &str,
        host_name: &str,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Devices {
        let all = db.read(repo::list).unwrap_or_default();
        Devices {
            db,
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            clock,
            mode: Mutex::new(None),
            tokens: watch::channel(
                all.into_iter()
                    .map(|d| (d.token_hash, d.id))
                    .collect::<HashMap<_, _>>(),
            )
            .0,
            touched: Mutex::default(),
        }
    }

    fn mode(&self) -> std::sync::MutexGuard<'_, Option<Mode>> {
        self.mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pairing_of(m: &Mode) -> Pairing {
        Pairing {
            pin: m.pin.clone(),
            expires_at: iso(m.expires),
            tries_left: m.tries,
        }
    }

    /// The paired devices and pairing mode; `current` is the device asking, if one is.
    pub fn list(&self, current: Option<String>) -> DeviceList {
        let now = (self.clock)();
        let pairing = self
            .mode()
            .as_ref()
            .filter(|m| m.expires > now)
            .map(Devices::pairing_of);
        DeviceList {
            devices: self
                .db
                .read(repo::list)
                .unwrap_or_default()
                .iter()
                .map(shown)
                .collect(),
            pairing,
            current,
        }
    }

    /// Pairing mode on, with a new PIN.
    pub fn start_pairing(&self) -> Pairing {
        let now = (self.clock)();
        let n = below(10u64.pow(PIN_DIGITS as u32));
        let next = Mode {
            pin: format!("{n:0width$}", width = PIN_DIGITS as usize),
            expires: now + PIN_TTL_SECS * 1000,
            tries: PIN_TRIES,
        };
        let pairing = Devices::pairing_of(&next);
        *self.mode() = Some(next);
        tracing::info!(module = "hosts", "pairing mode on");
        pairing
    }

    pub fn stop_pairing(&self) {
        *self.mode() = None;
    }

    /// `public.pair`: the PIN showing gives a device and its token.
    pub fn pair(&self, pin: &str, name: &str) -> Result<Paired, RpcError> {
        let now = (self.clock)();
        let tried = {
            let mut mode = self.mode();
            let (tried, next) = try_pin(mode.as_ref(), pin, now);
            *mode = next;
            tried
        };
        match tried {
            Tried::Off => {
                return Err(RpcError::Unavailable {
                    what: "pairing".into(),
                    reason: "the board isn't pairing: start pairing in Settings → Network access, then type the PIN it shows".into(),
                });
            }
            Tried::Wrong { left } => {
                tracing::warn!(module = "hosts", "a wrong pairing PIN ({left} tries left)");
                if left == 0 {
                    return Err(RpcError::Unavailable {
                        what: "pairing".into(),
                        reason: "too many wrong PINs: pairing has ended. Start it again on the board for a new PIN".into(),
                    });
                }
                return Err(RpcError::invalid(
                    "pin",
                    format!(
                        "that isn't the PIN the board shows ({left} {} left)",
                        if left == 1 { "try" } else { "tries" }
                    ),
                ));
            }
            Tried::Right => {}
        }
        let token = URL_SAFE_NO_PAD.encode(random_bytes::<32>());
        let trimmed: String = name.trim().chars().take(100).collect();
        let device = DeviceRow {
            id: uuid::Uuid::new_v4().to_string(),
            name: if trimmed.is_empty() {
                "Phone".into()
            } else {
                trimmed
            },
            token_hash: hash_of(&token),
            created_at: iso(now),
            last_used_at: None,
        };
        self.db
            .tx(|tx| repo::insert(tx, &device))
            .map_err(|e| RpcError::Unavailable {
                what: "pairing".into(),
                reason: e.to_string(),
            })?;
        self.tokens.send_modify(|all| {
            all.insert(device.token_hash.clone(), device.id.clone());
        });
        tracing::info!(module = "hosts", "paired a device: {}", device.name);
        Ok(Paired {
            token,
            device: shown(&device),
            host_id: self.host_id.clone(),
            host_name: self.host_name.clone(),
        })
    }

    /// Unpairs a device: its token is refused from now on, and `revoked` ends for it.
    pub fn revoke(&self, id: &str) -> Result<(), RpcError> {
        let deleted = self.db.tx(|tx| repo::delete(tx, id)).unwrap_or(false);
        if !deleted {
            return Err(RpcError::not_found("device", id));
        }
        self.tokens.send_modify(|all| all.retain(|_, d| d != id));
        tracing::info!(module = "hosts", "unpaired device {id}");
        Ok(())
    }

    /// The paired device whose token this is, if one is (noting when it was used, once a minute).
    pub fn by_token(&self, token: &str) -> Option<String> {
        let id = {
            let all = self.tokens.borrow();
            if all.is_empty() {
                return None;
            }
            all.get(&hash_of(token))?.clone()
        };
        let now = (self.clock)();
        let due = {
            let mut seen = self.touched.lock().unwrap_or_else(|e| e.into_inner());
            match seen.get(&id) {
                Some(last) if now - last < TOUCH_EVERY => false,
                _ => {
                    seen.insert(id.clone(), now);
                    true
                }
            }
        };
        if due {
            let at = iso(now);
            let _ = self.db.tx(|tx| repo::touch(tx, &id, &at));
        }
        Some(id)
    }

    /// Whether `id` is a device paired here now.
    pub fn is_paired(&self, id: &str) -> bool {
        self.tokens.borrow().values().any(|d| d == id)
    }

    /// Resolves once `id` is not (or no longer) a device paired here. A device of another board's is never paired here.
    pub async fn revoked(&self, id: &str) {
        let mut rx = self.tokens.subscribe();
        let _ = rx.wait_for(|all| !all.values().any(|d| d == id)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Devices.test.ts's `tryPin` cases.
    #[test]
    fn a_pin_with_spaces_or_dashes_is_taken_and_ends_the_mode() {
        let mode = Mode {
            pin: "123456".into(),
            expires: 1000,
            tries: 2,
        };
        assert_eq!(normal_pin(" 123-456 "), "123456");
        assert_eq!(try_pin(Some(&mode), "123 456", 0), (Tried::Right, None));
        let (first, after) = try_pin(Some(&mode), "654321", 0);
        assert_eq!(first, Tried::Wrong { left: 1 });
        assert_eq!(
            try_pin(after.as_ref(), "654321", 0),
            (Tried::Wrong { left: 0 }, None)
        );
        assert_eq!(try_pin(Some(&mode), "123456", 1000), (Tried::Off, None));
        assert_eq!(try_pin(None, "123456", 0), (Tried::Off, None));
    }

    #[test]
    fn a_hash_is_hex_sha256() {
        assert_eq!(
            hash_of("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(below(10) < 10);
    }
}
