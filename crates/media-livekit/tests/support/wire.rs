//! The network between two devices that connect directly, in tests: what they send each
//! other goes through here, so it can be cut off in the middle of a word, as when someone
//! walks out of reach. Neither is told.
//!
//! It works on what the two tell each other: each one's address is replaced by one of the
//! wire's, on this computer.
//!
//! It has threads of its own. On the test's runtime it would stand still whenever that is
//! busy, which the media server's way doesn't: the direct way would then come later than the
//! other for most of a minute, until the jitter buffer trusts the network again.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a thread with nothing to carry looks whether it's still needed.
const LOOKS: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Wire {
    cut: Arc<AtomicBool>,
    /// The test is over, and the threads with it.
    over: Arc<AtomicBool>,
    /// Each end, once plugged in: the socket that stands for a device, and the device.
    ends: [Arc<Mutex<Option<End>>>; 2],
}

type End = (Arc<UdpSocket>, SocketAddr);

impl Wire {
    /// `text`, what device `end` (0 or 1) says of itself, for the other one: with one
    /// address, which is the wire's.
    pub fn plug(&self, end: usize, text: &str) -> String {
        let mut stands_for = None;
        let mut out = String::new();
        for line in text.lines() {
            let line = if line.starts_with("a=candidate:") {
                let mut words: Vec<String> = line.split(' ').map(str::to_owned).collect();
                let Ok(ip) = words[4].parse::<Ipv4Addr>() else {
                    continue;
                };
                if stands_for.is_some() {
                    continue;
                }
                let socket = UdpSocket::bind((ip, 0)).unwrap();
                socket.set_read_timeout(Some(LOOKS)).unwrap();
                let device = SocketAddrV4::new(ip, words[5].parse().unwrap());
                words[5] = socket.local_addr().unwrap().port().to_string();
                stands_for = Some((Arc::new(socket), SocketAddr::V4(device)));
                words.join(" ")
            } else {
                line.to_owned()
            };
            out.push_str(&line);
            out.push_str("\r\n");
        }
        let (socket, device) = stands_for.expect("a device with an IPv4 address");
        *self.ends[end].lock().unwrap() = Some((socket.clone(), device));
        let (cut, over) = (self.cut.clone(), self.over.clone());
        let other = self.ends[1 - end].clone();
        std::thread::spawn(move || {
            let mut packet = [0; 2048];
            while !over.load(Ordering::SeqCst) {
                // Nothing came, or, on Windows, one it sent before found nobody.
                let Ok((length, _)) = socket.recv_from(&mut packet) else {
                    continue;
                };
                // Sent to `end`, so from the other: it goes on from the other's socket.
                let from = other.lock().unwrap().clone();
                if let Some((from, _)) = from
                    && !cut.load(Ordering::SeqCst)
                {
                    let _ = from.send_to(&packet[..length], device);
                }
            }
        });
        out
    }

    /// Nothing gets through any more, or everything does again.
    pub fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::SeqCst);
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
    }
}
