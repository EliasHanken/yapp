//! The network between two devices that connect directly, in tests: what they send each
//! other goes through here, so it can be cut off in the middle of a word, as when someone
//! walks out of reach. Neither is told.
//!
//! It works on what the two tell each other: each one's address is replaced by one of the
//! wire's, on this computer.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

#[derive(Default)]
pub struct Wire {
    cut: Arc<AtomicBool>,
    /// Each end, once plugged in: the socket that stands for a device, and the device.
    ends: [Arc<Mutex<Option<End>>>; 2],
    carrying: Mutex<Vec<JoinHandle<()>>>,
}

type End = (Arc<UdpSocket>, SocketAddr);

impl Wire {
    /// `text`, what device `end` (0 or 1) says of itself, for the other one: with one
    /// address, which is the wire's.
    pub async fn plug(&self, end: usize, text: &str) -> String {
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
                let socket = UdpSocket::bind((ip, 0)).await.unwrap();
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
        let (cut, other) = (self.cut.clone(), self.ends[1 - end].clone());
        self.carrying.lock().unwrap().push(tokio::spawn(async move {
            let mut packet = [0; 2048];
            while let Ok((length, _)) = socket.recv_from(&mut packet).await {
                // Sent to `end`, so from the other: it goes on from the other's socket.
                let from = other.lock().unwrap().clone();
                if let Some((from, _)) = from
                    && !cut.load(Ordering::SeqCst)
                {
                    let _ = from.send_to(&packet[..length], device).await;
                }
            }
        }));
        out
    }

    /// Nothing gets through any more, or everything does again.
    pub fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::SeqCst);
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        for task in self.carrying.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}
