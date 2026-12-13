use std::net::SocketAddr;

/// What a server does if it cannot use the port it should listen on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IfPortInUse {
    /// Return an error.
    #[default]
    Fail,

    /// Use a free port instead, and log a warning.
    UseFreePort,
}

impl IfPortInUse {
    /// Binds a listener to `addr` with `bind`.
    ///
    /// With [`Self::UseFreePort`], if the port of `addr` cannot be used, this binds a free port
    /// on the same IP instead, and logs a warning with `server_name` and the new port.
    ///
    /// `local_addr` returns the address that a listener is bound to.
    pub fn bind<T>(
        self,
        server_name: &str,
        addr: SocketAddr,
        mut bind: impl FnMut(SocketAddr) -> std::io::Result<T>,
        local_addr: impl FnOnce(&T) -> std::io::Result<SocketAddr>,
    ) -> std::io::Result<T> {
        match bind(addr) {
            Err(err) if self.should_use_free_port(&err) => {
                let listener = bind(SocketAddr::new(addr.ip(), 0)).map_err(|free_port_err| {
                    if is_same_error(&err, &free_port_err) {
                        free_port_err
                    } else {
                        std::io::Error::new(
                            free_port_err.kind(),
                            format!(
                                "{err}, and no free port could be used instead: {free_port_err}"
                            ),
                        )
                    }
                })?;
                re_log::warn!(
                    "Cannot use port {}: {err}. The {server_name} uses port {} instead.",
                    addr.port(),
                    local_addr(&listener)?.port()
                );
                Ok(listener)
            }
            result => result,
        }
    }

    /// Windows reports ports in its reserved ranges (Hyper-V, WSL, Docker)
    /// as `PermissionDenied`, so that also counts as "in use".
    fn should_use_free_port(self, err: &std::io::Error) -> bool {
        match self {
            Self::Fail => false,
            Self::UseFreePort => matches!(
                err.kind(),
                std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
            ),
        }
    }
}

/// Same kind and same message: [`std::io::Error`] is not [`PartialEq`].
fn is_same_error(a: &std::io::Error, b: &std::io::Error) -> bool {
    a.kind() == b.kind() && a.to_string() == b.to_string()
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};
    use std::net::SocketAddr;

    use super::IfPortInUse;

    const REQUESTED_PORT: u16 = 1234;
    const FREE_PORT: u16 = 5678;

    /// Binds [`REQUESTED_PORT`], which fails with `kind`, and returns the port that got bound.
    ///
    /// Only port zero can be bound, and that gives [`FREE_PORT`].
    fn bind(if_port_in_use: IfPortInUse, kind: ErrorKind) -> Result<u16, ErrorKind> {
        if_port_in_use
            .bind(
                "test server",
                SocketAddr::from(([127, 0, 0, 1], REQUESTED_PORT)),
                |addr| {
                    if addr.port() == 0 {
                        Ok(SocketAddr::new(addr.ip(), FREE_PORT))
                    } else {
                        Err(Error::from(kind))
                    }
                },
                |bound_addr| Ok(*bound_addr),
            )
            .map(|bound_addr| bound_addr.port())
            .map_err(|err| err.kind())
    }

    #[test]
    fn fail_returns_the_error() {
        assert_eq!(
            bind(IfPortInUse::Fail, ErrorKind::AddrInUse),
            Err(ErrorKind::AddrInUse)
        );
    }

    #[test]
    fn use_free_port_replaces_a_port_that_is_in_use() {
        assert_eq!(
            bind(IfPortInUse::UseFreePort, ErrorKind::AddrInUse),
            Ok(FREE_PORT)
        );
    }

    #[test]
    fn use_free_port_replaces_a_port_that_windows_reserves() {
        assert_eq!(
            bind(IfPortInUse::UseFreePort, ErrorKind::PermissionDenied),
            Ok(FREE_PORT)
        );
    }

    #[test]
    fn use_free_port_returns_other_errors() {
        assert_eq!(
            bind(IfPortInUse::UseFreePort, ErrorKind::AddrNotAvailable),
            Err(ErrorKind::AddrNotAvailable)
        );
    }

    /// The error if [`REQUESTED_PORT`] fails with `requested_port_err`,
    /// and port zero fails with `free_port_err`.
    fn bind_without_free_port(
        requested_port_err: fn() -> Error,
        free_port_err: fn() -> Error,
    ) -> Error {
        IfPortInUse::UseFreePort
            .bind(
                "test server",
                SocketAddr::from(([127, 0, 0, 1], REQUESTED_PORT)),
                |addr| {
                    Err::<SocketAddr, _>(if addr.port() == 0 {
                        free_port_err()
                    } else {
                        requested_port_err()
                    })
                },
                |bound_addr| Ok(*bound_addr),
            )
            .expect_err("no port can be bound")
    }

    #[test]
    fn use_free_port_reports_both_errors_if_no_port_is_free() {
        let err = bind_without_free_port(
            || Error::new(ErrorKind::AddrInUse, "port is in use"),
            || Error::new(ErrorKind::OutOfMemory, "no free port"),
        );
        assert_eq!(err.kind(), ErrorKind::OutOfMemory);
        assert_eq!(
            err.to_string(),
            "port is in use, and no free port could be used instead: no free port"
        );
    }

    #[test]
    fn use_free_port_reports_a_repeated_error_once() {
        let permission_denied = || Error::from(ErrorKind::PermissionDenied);
        let err = bind_without_free_port(permission_denied, permission_denied);
        assert_eq!(err.to_string(), permission_denied().to_string());
    }
}
