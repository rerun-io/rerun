#![cfg(feature = "server")]

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use re_chunk::Chunk;
use re_log_channel::DataSourceMessage;
use re_log_msg::LogMsg;
use re_sdk::relay_server::{RelayServerSink, RelayServerSinkError};
use re_sdk::{IfPortInUse, RecordingStreamBuilder};

const TIMEOUT: Duration = Duration::from_secs(10);

fn wait_for_server_shutdown(addr: SocketAddr) {
    let start_time = Instant::now();
    while start_time.elapsed() < TIMEOUT {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(100)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Rerun Relay did not stop listening on {addr}");
}

#[test]
fn relay_server_sink_streams_recording_data_and_shuts_down()
-> Result<(), Box<dyn std::error::Error>> {
    let sink = RelayServerSink::new(
        [127, 0, 0, 1],
        0,
        IfPortInUse::Fail,
        re_sdk::ServerOptions::default(),
    )?;
    let uri = sink.uri();
    assert_ne!(
        uri.origin.port, 0,
        "The URI must have the port the OS picked"
    );
    let addr = SocketAddr::from(([127, 0, 0, 1], uri.origin.port));

    let rec =
        RecordingStreamBuilder::new("rerun_example_relay_server_sink_test").set_sinks((sink,))?;

    rec.log(
        "test/points",
        &re_sdk_types::archetypes::Points2D::new([[1.0, 2.0]]),
    )?;
    rec.flush_blocking()?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let async_runtime = re_async::AsyncRuntimeHandle::new_native(runtime.handle().clone());
    let receiver = re_relay_client::read::stream(&async_runtime, uri);

    let start_time = Instant::now();
    loop {
        let remaining = TIMEOUT
            .checked_sub(start_time.elapsed())
            .expect("timed out waiting for logged data");

        let message = receiver.recv_timeout(remaining)?;
        if let Some(DataSourceMessage::LogMsg(LogMsg::ArrowMsg(received_store_id, arrow_msg))) =
            message.data()
        {
            let chunk = Chunk::from_arrow_msg(arrow_msg)?;
            if chunk.entity_path() == &"test/points".into() {
                assert_eq!(received_store_id, &rec.store_info().unwrap().store_id);
                assert_eq!(chunk.num_rows(), 1);
                break;
            }
        }
    }

    drop(rec);
    wait_for_server_shutdown(addr);

    Ok(())
}

#[test]
fn relay_server_sink_fails_when_port_is_taken() {
    let taken = TcpListener::bind("127.0.0.1:0").expect("failed to bind an ephemeral port");
    let port = taken.local_addr().expect("failed to read the port").port();

    let result = RelayServerSink::new(
        [127, 0, 0, 1],
        port,
        IfPortInUse::Fail,
        re_sdk::ServerOptions::default(),
    );

    assert!(
        matches!(
            &result,
            Err(RelayServerSinkError::Listen { err, .. })
                if err.kind() == std::io::ErrorKind::AddrInUse
        ),
        "Expected AddrInUse for port {port}, got {:?}",
        result.err()
    );
}

#[test]
fn relay_server_sink_uses_a_free_port_when_port_is_taken() -> Result<(), RelayServerSinkError> {
    let taken = TcpListener::bind("127.0.0.1:0").expect("failed to bind an ephemeral port");
    let taken_port = taken.local_addr().expect("failed to read the port").port();

    let sink = RelayServerSink::new(
        [127, 0, 0, 1],
        taken_port,
        IfPortInUse::UseFreePort,
        re_sdk::ServerOptions::default(),
    )?;

    let port = sink.uri().origin.port;
    assert_ne!(
        port, taken_port,
        "The URI must have the port the server uses"
    );
    assert_ne!(port, 0, "The URI must have the port the OS picked");

    Ok(())
}
