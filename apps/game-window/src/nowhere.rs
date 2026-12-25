//! A proxy that leads nowhere: the web view has to send everything through it, and it hangs up
//! on everyone. It keeps its port for as long as the window lives, so nobody else gets it.

use std::io;
use std::net::{SocketAddr, TcpListener};

pub fn open() -> io::Result<SocketAddr> {
    let socket = TcpListener::bind("127.0.0.1:0")?;
    let address = socket.local_addr()?;
    std::thread::spawn(move || {
        for caller in socket.incoming() {
            match caller {
                Ok(caller) => {
                    drop(caller);
                    #[cfg(feature = "trial")]
                    crate::trial::line("trial turned-away");
                }
                // Too many at once: they're gone in a moment.
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        }
    });
    Ok(address)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;

    use super::*;

    #[test]
    fn it_says_nothing_and_hangs_up() {
        let address = open().unwrap();
        for _ in 0..3 {
            let mut caller = TcpStream::connect(address).unwrap();
            let _ = caller.write_all(b"CONNECT site.test:443 HTTP/1.1\r\n\r\n");
            let mut heard = Vec::new();
            // Either way it ends: closed, or cut off with what we sent unread.
            let _ = caller.read_to_end(&mut heard);
            assert_eq!(heard, b"");
        }
    }
}
