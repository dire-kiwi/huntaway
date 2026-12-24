//! Phones and other devices paired with a PIN: each has a token of its own, of which only a hash is kept.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::app::App;
use crate::contract::types::{Device, DeviceList, Paired, Pairing};
use crate::error::{Res, invalid, not_found, unavailable};
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{hash, head, plural, same_secret, some, uuid};
use crate::platform::time;
use crate::{info, warn};

const PIN_DIGITS: usize = 6;
const PIN_TTL_MS: i64 = 5 * 60 * 1000;
const PIN_TRIES: i64 = 5;
const TOUCH_EVERY_MS: i64 = 60_000;

/// The PIN the board shows while it is pairing.
#[derive(Clone, Debug, PartialEq)]
struct Mode {
    pin: String,
    expires: i64,
    tries: i64,
}

#[derive(Default)]
pub struct Devices {
    mode: Mutex<Option<Mode>>,
    touched: Mutex<HashMap<String, i64>>,
    /// Told whenever a device is unpaired, for its streams to end.
    pub revoked: tokio::sync::watch::Sender<u64>,
}

#[derive(Debug, PartialEq)]
enum Tried {
    Off,
    Wrong(i64),
    Right,
}

fn try_pin(mode: &mut Option<Mode>, given: &str, now: i64) -> Tried {
    let Some(on) = mode.as_mut().filter(|m| m.expires > now) else {
        *mode = None;
        return Tried::Off;
    };
    let given: String = given.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    if same_secret(&given, &on.pin) {
        *mode = None;
        return Tried::Right;
    }
    on.tries -= 1;
    let left = on.tries.max(0);
    if left == 0 {
        *mode = None;
    }
    Tried::Wrong(left)
}

fn pairing(m: &Mode) -> Pairing {
    Pairing { pin: m.pin.clone(), expires_at: time::iso(m.expires), tries_left: m.tries }
}

fn every(c: &Connection) -> Res<Vec<Device>> {
    c.rows("SELECT id, name, created_at, last_used_at FROM device_tokens ORDER BY created_at, id", [])
}

impl Devices {
    fn mode(&self) -> std::sync::MutexGuard<'_, Option<Mode>> {
        self.mode.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn list(app: &App, current: Option<String>) -> Res<DeviceList> {
    let devices = app.read(|t| every(t))?;
    let pairing = app.devices.mode().as_ref().filter(|m| m.expires > time::now_ms()).map(pairing);
    Ok(DeviceList { devices, pairing, current })
}

pub fn start_pairing(app: &App) -> Pairing {
    use rand::Rng;
    let pin = format!("{:0PIN_DIGITS$}", rand::rng().random_range(0..10u32.pow(PIN_DIGITS as u32)));
    let mode = Mode { pin, expires: time::now_ms() + PIN_TTL_MS, tries: PIN_TRIES };
    let shown = pairing(&mode);
    *app.devices.mode() = Some(mode);
    info!("devices", "pairing mode on");
    shown
}

pub fn stop_pairing(app: &App) {
    *app.devices.mode() = None;
}

pub fn pair(app: &App, pin: &str, name: &str) -> Res<Paired> {
    match try_pin(&mut app.devices.mode(), pin, time::now_ms()) {
        Tried::Off => {
            return Err(unavailable("pairing", "the board isn't pairing: start pairing in Settings → Network access, then type the PIN it shows"));
        }
        Tried::Wrong(left) => {
            warn!("devices", "a wrong pairing PIN ({left} tries left)");
            return Err(if left == 0 {
                unavailable("pairing", "too many wrong PINs: pairing has ended. Start it again on the board for a new PIN")
            } else {
                let tries = plural(usize::try_from(left).unwrap_or(0), "try").replace("trys", "tries");
                invalid("pin", format!("that isn't the PIN the board shows ({tries} left)"))
            });
        }
        Tried::Right => {}
    }
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let device = Device { id: uuid(), name: some(head(name.trim(), 100)).unwrap_or_else(|| "Phone".into()), created_at: time::now(), last_used_at: None };
    let row = Cols::new().set("id", &device.id).set("name", &device.name).set("token_hash", hash(&token)).set("created_at", &device.created_at);
    app.tx(|t| t.insert("device_tokens", &row))?;
    info!("devices", "paired a device: {}", device.name);
    Ok(Paired { token, device, host_id: app.identity.host_id.clone(), host_name: app.identity.host_name.clone() })
}

pub fn revoke(app: &App, id: &str) -> Res<Value> {
    if app.tx(|t| t.run("DELETE FROM device_tokens WHERE id = ?", [id]))? == 0 {
        return Err(not_found("device", id));
    }
    app.devices.revoked.send_modify(|n| *n += 1);
    info!("devices", "unpaired device {id}");
    Ok(Value::Null)
}

/// The device whose token this is. That it was used is written down, once a minute at most.
pub fn by_token(app: &App, token: &str) -> Res<Option<String>> {
    let Some(id) = app.read(|t| t.one::<String>("SELECT id FROM device_tokens WHERE token_hash = ?", [hash(token)]))? else { return Ok(None) };
    let now = time::now_ms();
    let due = {
        let mut touched = app.devices.touched.lock().unwrap_or_else(PoisonError::into_inner);
        let due = touched.get(&id).is_none_or(|last| now - last >= TOUCH_EVERY_MS);
        if due {
            touched.insert(id.clone(), now);
        }
        due
    };
    if due {
        app.tx(|t| t.run("UPDATE device_tokens SET last_used_at = ? WHERE id = ?", params![time::iso(now), id]))?;
    }
    Ok(Some(id))
}

/// Until this device is unpaired.
pub async fn gone(app: &App, id: &str) {
    let mut told = app.devices.revoked.subscribe();
    loop {
        if app.read(|t| t.count("SELECT COUNT(*) FROM device_tokens WHERE id = ?", [id])).unwrap_or(1) == 0 || told.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_has_five_tries_and_a_time() {
        let on = || Some(Mode { pin: "012345".into(), expires: 100, tries: 2 });
        let mut mode = on();
        assert_eq!(try_pin(&mut mode, "012 345", 99), Tried::Right);
        assert_eq!(mode, None);
        let mut mode = on();
        assert_eq!(try_pin(&mut mode, "1", 99), Tried::Wrong(1));
        assert_eq!(try_pin(&mut mode, "1", 99), Tried::Wrong(0));
        assert_eq!(try_pin(&mut mode, "012345", 99), Tried::Off);
        assert_eq!(try_pin(&mut on(), "012345", 100), Tried::Off);
    }
}
