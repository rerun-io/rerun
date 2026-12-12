use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// How long to wait for the TCP handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(1);

/// Does any process, this one or another, accept TCP connections at `addr`?
///
/// An unspecified IP (`0.0.0.0` or `::`) is checked on the loopback IP of the same family
/// (`127.0.0.1` or `::1`), because Windows cannot connect to an unspecified IP.
///
/// Waits up to one second for the TCP handshake.
/// If no process is bound to `addr`, the connection fails right away, without waiting.
pub fn is_anyone_listening(addr: SocketAddr) -> bool {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    TcpStream::connect_timeout(&SocketAddr::new(ip, addr.port()), HANDSHAKE_TIMEOUT).is_ok()
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};

    use super::is_anyone_listening;

    #[test]
    fn only_a_bound_address_has_a_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(is_anyone_listening(addr));

        drop(listener);
        assert!(!is_anyone_listening(addr));
    }

    #[test]
    fn checks_loopback_for_an_unspecified_address() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(is_anyone_listening((Ipv4Addr::UNSPECIFIED, port).into()));
    }
}
