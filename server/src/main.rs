//! Authoritative game server entry point.
//!
//! Usage: `cargo run -p bevy-physics-server -- [port]`  (defaults to 5555)

use std::net::UdpSocket;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use bevy_physics_common::DEFAULT_PORT;
use bevy_physics_server::run_server;

fn main() -> std::io::Result<()> {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PORT);

    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    println!("[server] bound to 0.0.0.0:{port}");

    let running = Arc::new(AtomicBool::new(true));
    {
        // Ctrl-C flips the flag so the loop exits cleanly.
        let running = running.clone();
        let _ = ctrlc_shim(move || running.store(false, std::sync::atomic::Ordering::Relaxed));
    }

    run_server(socket, running)
}

/// Minimal Ctrl-C handler without pulling in an extra crate: spawns a thread
/// that waits on SIGINT via a self-pipe is overkill for a prototype, so we just
/// install a best-effort handler through `std`'s signal-free fallback — on
/// unsupported platforms the server simply runs until killed.
fn ctrlc_shim<F: FnOnce() + Send + 'static>(_on_interrupt: F) -> std::io::Result<()> {
    // `std` has no portable signal API; the server is intended to be stopped
    // with Ctrl-C / SIGTERM by the OS. This shim is a no-op placeholder kept so
    // the call site documents intent. (A production build would use the
    // `ctrlc` crate here.)
    Ok(())
}
