//! Paired devices (apps/server/src/hosts/Devices.ts, DeviceRepo.ts; HE-91; docs/plan/08-hosts.md, Paired devices),
//! what the phone app (apps/mobile) needs of a host: pairing mode is a PIN the board shows, one at a time, good for
//! `PIN_TTL_SECS` and one phone, ended by `PIN_TRIES` wrong ones. It lives in memory only. A paired device's token is
//! kept as its SHA-256 only (`device_tokens`); the hashes are in memory too, so a call with a device's token reads no
//! row. A device's session has `read` and `operate`.
//!
//! A device's relayed socket ends when it is unpaired (`revoked`), and so do its own calls and streams on this host
//! (`rpc::Server::dispatch_on`, R8.2): with `Unauthorized`, as AuthLive's race has it.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::device::{
    Device, DeviceList, PIN_DIGITS, PIN_TRIES, PIN_TTL_SECS, Paired, Pairing,
};
use huntaway_protocol::errors::RpcError;
use rusqlite::{OptionalExtension, params};
use sha2::Digest;

/// How often a device's `last_used_at` is written, at most (ms).
const TOUCH_EVERY_MS: i64 = 60_000;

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
    Wrong(i64),
    Right,
}

/// A PIN as typed: its digits, with any spaces or dashes a phone's keyboard put between them dropped.
pub fn normal_pin(given: &str) -> String {
    given
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

/// Two PINs compared in constant time.
fn same_pin(a: &str, b: &str) -> bool {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    x.len() == y.len() && x.iter().zip(y).fold(0u8, |acc, (p, q)| acc | (p ^ q)) == 0
}

/// What a PIN given at `now` comes to in pairing `mode`, and the mode after it. One right PIN ends the mode.
pub fn try_pin(mode: Option<&Mode>, given: &str, now: i64) -> (Tried, Option<Mode>) {
    let Some(mode) = mode.filter(|m| m.expires > now) else {
        return (Tried::Off, None);
    };
    if same_pin(&normal_pin(given), &mode.pin) {
        return (Tried::Right, None);
    }
    let left = mode.tries - 1;
    if left <= 0 {
        (Tried::Wrong(0), None)
    } else {
        (
            Tried::Wrong(left),
            Some(Mode {
                tries: left,
                ..mode.clone()
            }),
        )
    }
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn hash_of(token: &str) -> String {
    sha2::Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn defect(e: rusqlite::Error) -> RpcError {
    RpcError::Unavailable {
        what: "devices".into(),
        reason: e.to_string(),
    }
}

pub struct Devices {
    db: std::sync::Arc<Db>,
    host_id: String,
    host_name: String,
    mode: Mutex<Option<Mode>>,
    /// Every paired device's token hash, and the device.
    tokens: Mutex<HashMap<String, String>>,
    /// Bumped on every unpairing, for `revoked`'s waiters.
    unpaired: tokio::sync::watch::Sender<u64>,
    /// When each device's `last_used_at` was last written here (ms).
    touched: Mutex<HashMap<String, i64>>,
}

impl Devices {
    pub fn new(db: std::sync::Arc<Db>, host_id: &str, host_name: &str) -> Devices {
        let tokens = db
            .read(|c| {
                let mut s = c.prepare("SELECT token_hash, id FROM device_tokens")?;
                s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<Result<HashMap<_, _>, _>>()
            })
            .unwrap_or_default();
        Devices {
            db,
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            mode: Mutex::new(None),
            tokens: Mutex::new(tokens),
            unpaired: tokio::sync::watch::channel(0).0,
            touched: Mutex::default(),
        }
    }

    fn devices(&self) -> Result<Vec<Device>, RpcError> {
        self.db
            .read(|c| {
                let mut s = c.prepare(
                    "SELECT id, name, created_at, last_used_at FROM device_tokens ORDER BY created_at, id",
                )?;
                s.query_map([], |r| {
                    Ok(Device {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        created_at: r.get(2)?,
                        last_used_at: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()
            })
            .map_err(defect)
    }

    fn pairing_of(m: &Mode) -> Pairing {
        Pairing {
            pin: m.pin.clone(),
            expires_at: iso(m.expires),
            tries_left: m.tries,
        }
    }

    /// The paired devices and pairing mode; `current` is the device asking, if one is.
    pub fn list(&self, current: Option<String>) -> Result<DeviceList, RpcError> {
        let now = now_ms();
        let pairing = self
            .mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|m| m.expires > now)
            .map(Self::pairing_of);
        Ok(DeviceList {
            devices: self.devices()?,
            pairing,
            current,
        })
    }

    /// Pairing mode on, with a new PIN.
    pub fn start_pairing(&self) -> Pairing {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).expect("the system's random numbers");
        let n = u64::from_le_bytes(bytes) % 10u64.pow(PIN_DIGITS as u32);
        let next = Mode {
            pin: format!("{n:0width$}", width = PIN_DIGITS as usize),
            expires: now_ms() + PIN_TTL_SECS * 1000,
            tries: PIN_TRIES,
        };
        let shown = Self::pairing_of(&next);
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
        tracing::info!(module = "devices", "pairing mode on");
        shown
    }

    pub fn stop_pairing(&self) {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// `public.pair`: the PIN showing gives a device and its token.
    pub fn pair(&self, pin: &str, name: &str) -> Result<Paired, RpcError> {
        let tried = {
            let mut mode = self.mode.lock().unwrap_or_else(|e| e.into_inner());
            let (tried, next) = try_pin(mode.as_ref(), pin, now_ms());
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
            Tried::Wrong(left) => {
                tracing::warn!(
                    module = "devices",
                    "a wrong pairing PIN ({left} tries left)"
                );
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
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("the system's random numbers");
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let trimmed: String = name.trim().chars().take(100).collect();
        let device = Device {
            id: uuid::Uuid::new_v4().to_string(),
            name: if trimmed.is_empty() {
                "Phone".into()
            } else {
                trimmed
            },
            created_at: crate::about::now_iso(),
            last_used_at: None,
        };
        let hash = hash_of(&token);
        self.db
            .tx(|tx| {
                tx.execute(
                    "INSERT INTO device_tokens (id, name, token_hash, created_at, last_used_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![device.id, device.name, hash, device.created_at, device.last_used_at],
                )
            })
            .map_err(defect)?;
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hash, device.id.clone());
        tracing::info!(module = "devices", "paired a device: {}", device.name);
        Ok(Paired {
            token,
            device,
            host_id: self.host_id.clone(),
            host_name: self.host_name.clone(),
        })
    }

    /// Unpairs a device: its token is refused from now on.
    pub fn revoke(&self, id: &str) -> Result<(), RpcError> {
        let gone = self
            .db
            .tx(|tx| {
                tx.query_row(
                    "DELETE FROM device_tokens WHERE id = ?1 RETURNING id",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            })
            .map_err(defect)?;
        if gone.is_none() {
            return Err(RpcError::not_found("device", id));
        }
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, d| d != id);
        self.unpaired.send_modify(|n| *n += 1);
        tracing::info!(module = "devices", "unpaired device {id}");
        Ok(())
    }

    /// Done once `id` is not (or no longer) a device paired here: what a device's relayed socket ends on.
    pub async fn revoked(&self, id: &str) {
        let mut changes = self.unpaired.subscribe();
        loop {
            let paired = self
                .tokens
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
                .any(|d| d == id);
            if !paired || changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// The paired device whose token this is, if one is (noting when it was used, once a minute).
    pub fn by_token(&self, token: &str) -> Option<String> {
        let id = {
            let all = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
            if all.is_empty() {
                return None;
            }
            all.get(&hash_of(token)).cloned()?
        };
        let now = now_ms();
        let due = {
            let mut seen = self.touched.lock().unwrap_or_else(|e| e.into_inner());
            match seen.get(&id) {
                Some(last) if now - last < TOUCH_EVERY_MS => false,
                _ => {
                    seen.insert(id.clone(), now);
                    true
                }
            }
        };
        if due {
            let at = crate::about::now_iso();
            let _ = self.db.tx(|tx| {
                tx.execute(
                    "UPDATE device_tokens SET last_used_at = ?1 WHERE id = ?2",
                    params![at, id],
                )
            });
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(tries: i64) -> Mode {
        Mode {
            pin: "123456".into(),
            expires: 1_000,
            tries,
        }
    }

    /// Devices.test.ts's PIN cases.
    #[test]
    fn a_pin_is_right_once_and_wrong_ones_end_it() {
        assert_eq!(try_pin(None, "123456", 0), (Tried::Off, None));
        assert_eq!(try_pin(Some(&mode(5)), "123456", 1_000), (Tried::Off, None));
        assert_eq!(try_pin(Some(&mode(5)), "123 456", 0), (Tried::Right, None));
        assert_eq!(try_pin(Some(&mode(5)), "123-456", 0), (Tried::Right, None));
        assert_eq!(
            try_pin(Some(&mode(5)), "000000", 0),
            (Tried::Wrong(4), Some(mode(4)))
        );
        assert_eq!(
            try_pin(Some(&mode(1)), "000000", 0),
            (Tried::Wrong(0), None)
        );
    }

    #[test]
    fn a_device_pairs_with_the_pin_and_its_token_is_its_session_until_unpaired() {
        let dir = tempfile::tempdir().unwrap();
        let data = huntaway_store::datadir::DataDir::open(dir.path()).unwrap();
        let events = std::sync::Arc::new(huntaway_platform::events::Events::new());
        let (db, _) = Db::open(&data, events, false, &mut |_| {}).unwrap();
        let devices = Devices::new(std::sync::Arc::new(db), "host-1", "box");
        assert!(matches!(
            devices.pair("123456", "Pixel"),
            Err(RpcError::Unavailable { .. })
        ));
        let pairing = devices.start_pairing();
        assert_eq!(pairing.pin.len(), 6);
        assert_eq!(devices.list(None).unwrap().pairing, Some(pairing.clone()));
        let wrong = if pairing.pin == "000000" {
            "111111"
        } else {
            "000000"
        };
        assert_eq!(
            devices.pair(wrong, "Pixel").unwrap_err(),
            RpcError::invalid("pin", "that isn't the PIN the board shows (4 tries left)")
        );
        let paired = devices.pair(&pairing.pin, "  Pixel 8 ").unwrap();
        assert_eq!(
            (paired.device.name.as_str(), paired.host_id.as_str()),
            ("Pixel 8", "host-1")
        );
        // One phone per PIN.
        assert!(devices.list(None).unwrap().pairing.is_none());
        assert_eq!(
            devices.by_token(&paired.token),
            Some(paired.device.id.clone())
        );
        assert!(
            devices.list(None).unwrap().devices[0]
                .last_used_at
                .is_some()
        );
        assert_eq!(devices.by_token("nope"), None);
        devices.revoke(&paired.device.id).unwrap();
        assert_eq!(devices.by_token(&paired.token), None);
        assert_eq!(
            devices.revoke(&paired.device.id).unwrap_err(),
            RpcError::not_found("device", &paired.device.id)
        );
    }
}
