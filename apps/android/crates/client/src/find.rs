//! Finding boards on the phone's network, and getting a token from one.

use std::net::{IpAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::Message;

use crate::logic::connect::{add_found, candidates, found_board};
use crate::socket::{Ws, health, websocket};
use crate::wire::{self, text};
use crate::{BoardLink, CallError, FoundBoard, Pending, Wake};

const CONNECT: Duration = Duration::from_secs(10);
const PROBE: Duration = Duration::from_millis(1500);
const PROBES: usize = 32;
/// A prober needs little, and there are many.
const PROBE_STACK: usize = 256 * 1024;

pub(crate) fn connect(link: BoardLink, pin: Option<String>, device_name: String) -> Pending<BoardLink> {
    let (reply, pending) = Pending::channel();
    let work = move || {
        let _nobody_waits = reply.send(token(&link, pin, &device_name).map(|token| BoardLink { url: link.url, token }));
    };
    // Without a thread `reply` is dropped, and the answer is that the board went away.
    let _spawned = std::thread::Builder::new().name("huntaway-pair".into()).spawn(work);
    pending
}

fn token(link: &BoardLink, pin: Option<String>, device_name: &str) -> Result<String, CallError> {
    let unanswered = |why: String| CallError::offline(format!("{} didn't answer. Is the address right, and is the phone on its network? ({why})", link.url));
    let until = Instant::now() + CONNECT;
    let mut ws = websocket(&link.url, "/api/rpc", CONNECT).map_err(unanswered)?;
    wire::exit(&mut ask(&mut ws, 1, "public.health", &Value::Null, until).map_err(unanswered)?).map_err(|e| unanswered(e.text))?;
    if let Some(pin) = pin {
        let mut exit = ask(&mut ws, 2, "public.pair", &json!({ "pin": pin, "name": device_name }), until).map_err(unanswered)?;
        // Its reason is a sentence for the person already.
        let reason = exit.pointer("/cause/0/error/reason").and_then(Value::as_str).map(str::to_owned);
        let paired = wire::exit(&mut exit).map_err(|e| CallError { text: reason.unwrap_or(e.text), tag: e.tag })?;
        return Ok(text(&paired, "token").into());
    }
    if !link.token.is_empty() {
        return Ok(link.token.clone());
    }
    let open = wire::exit(&mut ask(&mut ws, 3, "public.openToken", &Value::Null, until).map_err(unanswered)?);
    let why = "This board needs its token: copy its link from Settings → Network access on the board.";
    open.map(|open| text(&open, "token").into()).map_err(|e| CallError { tag: e.tag, text: why.into() })
}

/// One call on a socket nothing else uses. Answers its `Exit`.
fn ask(ws: &mut Ws, id: u64, method: &str, payload: &Value, until: Instant) -> Result<Value, String> {
    let gone = |e: tungstenite::Error| e.to_string();
    ws.send(Message::text(wire::request(id, method, payload, ""))).map_err(gone)?;
    let mut buffer = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("it took too long".into());
        }
        ws.get_ref().tcp().set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
        match ws.read() {
            Ok(message) => buffer.extend_from_slice(&message.into_data()),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(gone(e)),
        }
        for mut frame in wire::lines(&mut buffer) {
            match text(&frame, "_tag") {
                "Exit" => return Ok(frame.get_mut("exit").map(Value::take).unwrap_or_default()),
                "Defect" => return Err("it isn't a board this app can talk to".into()),
                _ => {}
            }
        }
    }
}

pub(crate) struct Finding {
    stop: AtomicBool,
    state: Mutex<State>,
}

struct State {
    /// The addresses not asked yet, the nearest last.
    left: Vec<String>,
    /// Probers still at work.
    working: usize,
    found: Vec<FoundBoard>,
}

impl Finding {
    pub fn found(&self) -> (Vec<FoundBoard>, bool) {
        let state = self.state();
        (state.found.clone(), state.working > 0)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Option<String> {
        if self.stop.load(Ordering::Acquire) { None } else { self.state().left.pop() }
    }
}

pub(crate) fn search(port: u16, extra: &[String], wake: Wake) -> Arc<Finding> {
    let mut left = candidates(own_address().as_deref(), extra, port);
    left.reverse();
    let probers = left.len().min(PROBES);
    let finding = Arc::new(Finding { stop: AtomicBool::new(false), state: Mutex::new(State { left, working: probers, found: Vec::new() }) });
    for _ in 0..probers {
        let (own, wake) = (finding.clone(), wake.clone());
        let probe = move || {
            while let Some(url) = own.next() {
                let board = health(&url, PROBE).and_then(|health| found_board(&url, &health));
                if board.is_some_and(|board| add_found(&mut own.state().found, board)) && !own.stop.load(Ordering::Acquire) {
                    wake();
                }
            }
            let done = {
                let mut state = own.state();
                state.working -= 1;
                state.working == 0
            };
            if done && !own.stop.load(Ordering::Acquire) {
                wake();
            }
        };
        if std::thread::Builder::new().name("huntaway-probe".into()).stack_size(PROBE_STACK).spawn(probe).is_err() {
            finding.state().working -= 1;
        }
    }
    finding
}

/// This phone's address on its own network. Connecting a UDP socket sends nothing: it only picks the way out, which a VPN
/// may take over for the internet but seldom for a private network.
fn own_address() -> Option<String> {
    ["192.168.0.1:9", "10.0.0.1:9", "172.16.0.1:9", "1.1.1.1:9"].into_iter().find_map(|to| {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect(to).ok()?;
        match socket.local_addr().ok()?.ip() {
            IpAddr::V4(ip) if ip.is_private() => Some(ip.to_string()),
            _ => None,
        }
    })
}
