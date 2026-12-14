use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

/// The address a client on this machine connects to, to reach a server bound at `bind_addr`.
///
/// An unspecified IP (`0.0.0.0` or `::`) becomes the loopback IP of the same family
/// (`127.0.0.1` or `::1`), because an unspecified IP is not a valid destination
/// (Windows refuses to connect to it).
pub fn connect_addr(mut bind_addr: SocketAddr) -> SocketAddr {
    if bind_addr.ip().is_unspecified() {
        if bind_addr.is_ipv4() {
            bind_addr.set_ip(Ipv4Addr::LOCALHOST.into());
        } else {
            bind_addr.set_ip(Ipv6Addr::LOCALHOST.into());
        }
    }
    bind_addr
}

#[cfg(test)]
mod tests {
    use super::connect_addr;

    #[test]
    fn unspecified_becomes_loopback_of_the_same_family() {
        let connect = |addr: &str| connect_addr(addr.parse().unwrap()).to_string();
        assert_eq!(connect("0.0.0.0:9876"), "127.0.0.1:9876");
        assert_eq!(connect("[::]:9876"), "[::1]:9876");
        assert_eq!(connect("192.168.0.2:9876"), "192.168.0.2:9876");
        assert_eq!(connect("[fe80::1%3]:9876"), "[fe80::1%3]:9876");
    }
}
