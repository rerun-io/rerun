#![cfg(not(target_arch = "wasm32"))]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

/// Returns an IP that other machines could use to reach this one, if there is one.
fn non_loopback_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("failed to bind a UDP socket");
    // Connecting a UDP socket sends nothing, but picks the interface that routes to TEST-NET-1.
    // Without such a route, there is no IP to test with.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = socket
        .local_addr()
        .expect("failed to read the UDP socket address")
        .ip();
    if ip.is_loopback() { None } else { Some(ip) }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_accepts_connections_from_this_machine_by_default() {
    let handle = re_db_local::Args {
        temporary: true,
        port: 0,
        ..Default::default()
    }
    .create_server_handle(re_build_info::cargo_build_info!())
    .await
    .expect("failed to start server");
    let port = handle.connect_addr().port();

    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("failed to connect through loopback");

    let Some(ip) = non_loopback_ip() else {
        eprintln!("Skipping the non-loopback check: this machine has no non-loopback IP");
        return;
    };
    assert!(
        TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_secs(1)).is_err(),
        "The server accepted a connection on {ip}"
    );
}
