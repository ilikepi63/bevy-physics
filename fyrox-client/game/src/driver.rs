//! E2E test driver — a WebDriver-style automation port (opt-in via
//! `BEVYMMO_DRIVER=127.0.0.1:7777`).
//!
//! A test harness connects over TCP and sends one text command per line; each
//! gets exactly one JSON reply line. Commands are drained on the game thread
//! once per frame (see `Game::handle_driver`), so they see the same state the
//! game does and input is injected *in-process* — no XTEST, no focus stealing,
//! no keystrokes leaking into other windows.
//!
//! Protocol (see `e2e/driver.py` for the client side):
//!   state                → snapshot of game state (JSON object)
//!   key <Name> down|up   → press/release a key (W, A, S, D, R, Space, B, Escape, Digit1..5)
//!   look <yaw> <pitch>   → set the orbit camera (radians)
//!   quit                 → exit the process

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

/// One command line from the harness plus the channel its reply goes back on.
pub struct Request {
    pub line: String,
    pub reply: Sender<String>,
}

#[derive(Debug)]
pub struct Driver {
    rx: Mutex<Receiver<Request>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").field("line", &self.line).finish()
    }
}

impl Driver {
    /// Requests queued since the last frame.
    pub fn drain(&self) -> Vec<Request> {
        let rx = self.rx.lock().unwrap();
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }
}

/// Bind the automation port and accept harness connections on a background
/// thread (one thread per connection; requests funnel into one channel).
pub fn start(addr: &str) -> std::io::Result<Driver> {
    let listener = TcpListener::bind(addr)?;
    let (tx, rx) = channel::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let Ok(read_half) = stream.try_clone() else {
                    return;
                };
                let mut out = stream;
                for line in BufReader::new(read_half).lines() {
                    let Ok(line) = line else { break };
                    let (reply_tx, reply_rx) = channel();
                    if tx.send(Request { line, reply: reply_tx }).is_err() {
                        return;
                    }
                    // Blocks until the game thread answers on its next frame.
                    let Ok(reply) = reply_rx.recv() else { return };
                    if writeln!(out, "{reply}").is_err() {
                        break;
                    }
                }
            });
        }
    });
    Ok(Driver { rx: Mutex::new(rx) })
}

/// Parse a harness key name (`W`, `Space`, `Digit1`, …) into a winit key code.
pub fn parse_key(name: &str) -> Option<fyrox::keyboard::KeyCode> {
    use fyrox::keyboard::KeyCode::*;
    Some(match name {
        "W" => KeyW,
        "A" => KeyA,
        "S" => KeyS,
        "D" => KeyD,
        "R" => KeyR,
        "B" => KeyB,
        "Space" => Space,
        "Escape" => Escape,
        "Digit1" | "1" => Digit1,
        "Digit2" | "2" => Digit2,
        "Digit3" | "3" => Digit3,
        "Digit4" | "4" => Digit4,
        "Digit5" | "5" => Digit5,
        _ => return None,
    })
}

/// JSON helpers — the reply shapes are tiny, so no serde_json dependency.
pub fn vec3(v: Option<[f32; 3]>) -> String {
    match v {
        Some([x, y, z]) => format!("[{x:.4},{y:.4},{z:.4}]"),
        None => "null".into(),
    }
}

pub fn error(msg: &str) -> String {
    format!("{{\"ok\":false,\"error\":{:?}}}", msg)
}
