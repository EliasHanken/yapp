//! Whose program is at the other end of a connection on this computer. Linux says so in
//! `/proc/net/tcp`, which lists each connection with its user.

use std::net::{SocketAddr, SocketAddrV4};

/// Whether the program that connected from `from` to our `to` runs as the same user as
/// this app. Not knowing is a no.
pub(super) fn is_ours(from: SocketAddr, to: SocketAddr) -> bool {
    let (SocketAddr::V4(from), SocketAddr::V4(to)) = (from, to) else {
        return false;
    };
    let table = std::fs::read_to_string("/proc/net/tcp");
    match (table, me()) {
        (Ok(table), Some(me)) => owner(&table, from, to) == Some(me),
        _ => false,
    }
}

/// The user this app runs as.
#[cfg(unix)]
fn me() -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid())
}

#[cfg(not(unix))]
fn me() -> Option<u32> {
    None
}

/// The user whose connection from `from` to `to` is in `table`.
fn owner(table: &str, from: SocketAddrV4, to: SocketAddrV4) -> Option<u32> {
    // The address as the kernel holds it in memory, so in this computer's byte order.
    let written = |at: SocketAddrV4| {
        let ip = u32::from_ne_bytes(at.ip().octets());
        format!("{ip:08X}:{:04X}", at.port())
    };
    let (from, to) = (written(from), written(to));
    table.lines().find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let theirs = fields.next()? == from && fields.next()? == to;
        // State, queues, timer, retransmits; then the user.
        fields.nth(4)?.parse().ok().filter(|_| theirs)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_endian = "little")]
    fn a_connections_user_is_read_from_the_kernels_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when \
            retrnsmt   uid  timeout inode\n   \
            0: 0100007F:C000 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1\n   \
            1: 0100007F:C000 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 2 1\n   \
            2: 0100007F:D431 0100007F:C000 01 00000000:00000000 00:00000000 00000000  1001        0 3 1\n";
        let at = |port| SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port);
        assert_eq!(owner(table, at(0xD431), at(0xC000)), Some(1001));
        assert_eq!(owner(table, at(0xC000), at(0xD431)), Some(1000));
        assert_eq!(owner(table, at(0xD432), at(0xC000)), None);
        assert_eq!(owner("", at(0xD431), at(0xC000)), None);
    }
}
