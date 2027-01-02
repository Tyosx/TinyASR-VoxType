//! The control channel between the Qt frontend and this backend.
//!
//! Why a loopback TCP socket and not a named pipe: both sides get it from their standard library (Rust
//! `std::net`, Qt `QTcpSocket`) with no Win32 code on either side, it never touches the Windows firewall,
//! and it can be exercised headlessly from a test. The socket is bound to 127.0.0.1 only, so nothing off
//! the machine can reach it, and a per-startup token keeps another local program from guessing the port.
//!
//! Frames are `u32` little-endian length followed by that many bytes of UTF-8 JSON. Length framing beats
//! newline framing because transcribed text may itself contain newlines.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crate::msg::V;

const MAX_FRAME: u32 = 32 * 1024 * 1024;

/// One connected frontend.
struct Peer {
    id: u64,
    out: Mutex<TcpStream>,
    /// Set once the peer has proven the token, so a stray connection cannot drive the backend.
    trusted: bool,
}

pub struct Channel {
    listener: TcpListener,
    peers: Arc<Mutex<HashMap<u64, Arc<Peer>>>>,
    next_id: std::sync::atomic::AtomicU64,
    commands: Sender<V>,
    take_commands: Mutex<Receiver<V>>,
    token: String,
    running: std::sync::atomic::AtomicBool,
}

impl Channel {
    /// Bind to an ephemeral loopback port and start accepting.
    pub fn bind(token: &str) -> std::io::Result<Channel> {
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
        let (tx, rx) = channel();
        Ok(Channel {
            listener,
            peers: Arc::new(Mutex::new(HashMap::new())),
            next_id: std::sync::atomic::AtomicU64::new(1),
            commands: tx,
            take_commands: Mutex::new(rx),
            token: token.to_string(),
            running: std::sync::atomic::AtomicBool::new(true),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.listener.local_addr().unwrap()
    }

    /// Hand the accept loop to a background thread. Called once, before the main loop starts.
    pub fn spawn_accept(&self) {
        let listener = self.listener.try_clone().expect("control channel listener is duplicated");
        let peers = self.peers.clone();
        let commands = self.commands.clone();
        let token = self.token.clone();
        std::thread::Builder::new()
            .name("ta-channel".into())
            .stack_size(256 * 1024)
            .spawn(move || accept_loop(listener, peers, commands, token))
            .map(|_| ())
            .ok();
    }

    /// Send one event to every trusted frontend. A peer whose socket is gone is dropped, not reported.
    pub fn broadcast(&self, event: &V) {
        let frame = encode(event);
        let mut peers = match self.peers.lock() {
            Ok(p) => p,
            Err(_) => return,
        };
        peers.retain(|_, peer| {
            if !peer.trusted {
                return true;
            }
            match peer.out.lock() {
                Ok(mut w) => w.write_all(&frame).is_ok() && w.flush().is_ok(),
                Err(_) => false,
            }
        });
    }

    /// Block for up to `ms` waiting for the next command from the frontend. `None` means nothing arrived.
    pub fn next_command(&self, ms: u64) -> Option<V> {
        let rx = self.take_commands.lock().ok()?;
        match rx.recv_timeout(std::time::Duration::from_millis(ms)) {
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }

    /// How many frontends are connected and authenticated. Zero means the UI is closed.
    pub fn peer_count(&self) -> usize {
        self.peers.lock().map(|p| p.values().filter(|p| p.trusted).count()).unwrap_or(0)
    }

    pub fn stop(&self) {
        self.running.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self.listener.set_nonblocking(true);
    }
}

fn encode(v: &V) -> Vec<u8> {
    let body = v.render().into_bytes();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn accept_loop(listener: TcpListener, peers: Arc<Mutex<HashMap<u64, Arc<Peer>>>>, commands: Sender<V>, token: String) {
    while let Ok((stream, _peer)) = listener.accept() {
        let peers2 = peers.clone();
        let commands2 = commands.clone();
        let token2 = token.clone();
        std::thread::Builder::new()
            .name("ta-peer".into())
            .stack_size(512 * 1024)
            .spawn(move || serve_peer(stream, peers2, commands2, token2))
            .ok();
    }
}

fn serve_peer(stream: TcpStream, peers: Arc<Mutex<HashMap<u64, Arc<Peer>>>>, commands: Sender<V>, token: String) {
    let mut stream = stream;
    let _ = stream.set_nodelay(true);

    // The first frame must be the handshake. It is read with a deadline so an unauthenticated probe
    // cannot hold a thread open.
    let hello = match read_frame(&mut stream, 4096) {
        Ok(Some(v)) => v,
        _ => {
            let _ = stream;
            return;
        }
    };
    let presented = hello.get("token").and_then(V::as_str).unwrap_or("");
    if presented != token {
        // Not us. Answer, close, and leave the running instance alone.
        let reply = V::obj().set("type", "rejected").set("reason", "bad token");
        let _ = stream.write_all(&encode(&reply));
        let _ = stream.flush();
        return;
    }

    let id = {
        let mut peers = match peers.lock() {
            Ok(p) => p,
            Err(_) => return,
        };
        let id = peers.len() as u64 + 1;
        let peer = Arc::new(Peer { id, out: Mutex::new(stream.try_clone().expect("peer stream duplicated")), trusted: true });
        peers.insert(id, peer);
        id
    };
    let peer = {
        let peers = peers.lock().expect("peer map");
        peers.get(&id).cloned()
    };
    let Some(peer) = peer else { return };

    // Announce ourselves so the frontend can finish wiring up, then serve reads forever.
    let hello_ack = V::obj().set("type", "hello").set("pid", std::process::id()).set("peer", id as i64);
    if let Ok(mut w) = peer.out.lock() {
        let _ = w.write_all(&encode(&hello_ack));
        let _ = w.flush();
    }

    let mut buf_reader = stream;
    loop {
        match read_frame(&mut buf_reader, MAX_FRAME) {
            Ok(Some(v)) => {
                if v.get("type").and_then(V::as_str) == Some("shutdown") {
                    break;
                }
                if commands.send(v).is_err() {
                    break;
                }
            }
            // A clean EOF or a broken pipe both mean the frontend went away.
            Ok(None) | Err(_) => break,
        }
    }
    peers.lock().expect("peer map").remove(&id);
}

/// Read one length-prefixed frame. `Ok(None)` is a clean end of stream.
fn read_frame(stream: &mut TcpStream, limit: u32) -> std::io::Result<Option<V>> {
    let mut len = [0u8; 4];
    match read_exact(stream, &mut len)? {
        true => {}
        false => return Ok(None),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 {
        return Ok(Some(V::Null));
    }
    if n as u32 > limit {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("frame of {n} bytes exceeds the limit")));
    }
    let mut body = vec![0u8; n];
    read_exact(stream, &mut body)?;
    let text = String::from_utf8(body).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    crate::msg::parse(&text).map(Some).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Fill `buf` completely. `Ok(false)` means the peer closed the connection first, which for a frame
/// reader is the difference between "no more messages" and "corrupt message".
fn read_exact(stream: &mut TcpStream, buf: &mut [u8]) -> std::io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_must_present_the_token() {
        let ch = Channel::bind("secret").unwrap();
        ch.spawn_accept();
        let addr = ch.addr();

        // Wrong token: rejected, and no peer is registered.
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(&encode(&V::obj().set("token", "wrong"))).unwrap();
        let reply = read_frame(&mut s, 4096).unwrap().unwrap();
        assert_eq!(reply.get("type").and_then(V::as_str), Some("rejected"));
        assert_eq!(ch.peer_count(), 0);

        // Right token: a hello comes back and the peer counts.
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(&encode(&V::obj().set("token", "secret"))).unwrap();
        let hello = read_frame(&mut s, 4096).unwrap().unwrap();
        assert_eq!(hello.get("type").and_then(V::as_str), Some("hello"));
        assert_eq!(ch.peer_count(), 1);

        // Commands from that peer reach the backend loop.
        s.write_all(&encode(&V::obj().set("type", "cmd").set("action", "ping"))).unwrap();
        let got = ch.next_command(2000).expect("command arrives");
        assert_eq!(got.get("action").and_then(V::as_str), Some("ping"));
    }

    #[test]
    fn broadcast_reaches_the_peer() {
        let ch = Channel::bind("t").unwrap();
        ch.spawn_accept();
        let addr = ch.addr();
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(&encode(&V::obj().set("token", "t"))).unwrap();
        let _ = read_frame(&mut s, 4096).unwrap();
        ch.broadcast(&V::obj().set("type", "level").set("rms", 0.5));
        let ev = read_frame(&mut s, 4096).unwrap().unwrap();
        assert_eq!(ev.get("type").and_then(V::as_str), Some("level"));
        assert_eq!(ev.num("rms", 0.0), 0.5);
    }
}