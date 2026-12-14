use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};

use crate::IfPortInUse;

/// Owns the sockets that reserve a server's address.
///
/// A listener on an unspecified IPv6 address also accepts IPv4 connections, on every OS.
pub struct DualStackListener {
    listener: TcpListener,
    local_addr: SocketAddr,
    ipv4_fallback: Option<WindowsIpv4Fallback>,
}

/// Covers IPv4 when a Windows server listens on an unspecified IPv6 address.
///
/// Windows sockets are not dual-stack by default, and `TcpListener` cannot enable dual-stack mode.
///
/// TODO(rust-lang/rust#130668): drop once `TcpListener::bind` can opt into dual-stack.
struct WindowsIpv4Fallback {
    listener: TcpListener,
    local_addr: SocketAddr,
}

impl DualStackListener {
    /// Binds `addr` and retains ownership of the resulting socket.
    ///
    /// If the requested port is zero, [`Self::local_addr`] returns the OS-assigned port.
    ///
    /// With [`IfPortInUse::UseFreePort`], a port that is already in use is replaced
    /// by a free port on the same IP, and a warning says which port `server_name` uses.
    ///
    /// If the address is a loopback address, this logs how to accept connections from other machines.
    pub fn bind(
        server_name: &str,
        addr: SocketAddr,
        if_port_in_use: IfPortInUse,
    ) -> std::io::Result<Self> {
        let listener = if_port_in_use.bind(server_name, addr, Self::bind_exact, |listener| {
            Ok(listener.local_addr)
        })?;
        if listener.local_addr.ip().is_loopback() {
            re_log::info!(
                gui_notification = false,
                "The {server_name} only accepts connections from this machine. Listen on `0.0.0.0` to also accept connections from other machines, or through published container ports."
            );
        }
        Ok(listener)
    }

    fn bind_exact(addr: SocketAddr) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;

        let ipv4_fallback =
            if cfg!(windows) && matches!(addr.ip(), IpAddr::V6(ipv6) if ipv6.is_unspecified()) {
                // Both sockets must use the same OS-assigned port.
                let local_addr =
                    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, local_addr.port()));
                Some(WindowsIpv4Fallback {
                    listener: TcpListener::bind(local_addr)?,
                    local_addr,
                })
            } else {
                None
            };

        Ok(Self {
            listener,
            local_addr,
            ipv4_fallback,
        })
    }

    /// Returns the reserved address.
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns the socket bound to [`Self::local_addr`],
    /// and the socket that covers IPv4 on Windows, if there is one.
    pub fn into_std(self) -> (TcpListener, Option<TcpListener>) {
        let Self {
            listener,
            local_addr: _,
            ipv4_fallback,
        } = self;
        (listener, ipv4_fallback.map(|fallback| fallback.listener))
    }
}

impl std::fmt::Display for DualStackListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.local_addr)?;
        if let Some(fallback) = &self.ipv4_fallback {
            write!(f, " and {}", fallback.local_addr)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};

    use super::DualStackListener;
    use crate::IfPortInUse;

    #[test]
    fn resolves_and_reserves_an_automatic_port() {
        let listener = DualStackListener::bind(
            "test server",
            (Ipv4Addr::LOCALHOST, 0).into(),
            IfPortInUse::Fail,
        )
        .unwrap();
        let local_addr = listener.local_addr();

        assert_ne!(local_addr.port(), 0);
        assert_eq!(
            TcpListener::bind(local_addr).unwrap_err().kind(),
            std::io::ErrorKind::AddrInUse
        );
    }

    #[test]
    fn falls_back_to_a_free_port() {
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let taken_addr = taken.local_addr().unwrap();

        let listener =
            DualStackListener::bind("test server", taken_addr, IfPortInUse::UseFreePort).unwrap();

        assert_eq!(listener.local_addr().ip(), taken_addr.ip());
        assert_ne!(listener.local_addr().port(), taken_addr.port());
        assert_ne!(listener.local_addr().port(), 0);
    }
}
