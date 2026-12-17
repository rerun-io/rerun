"""Tests for the descriptor of the sink that hosts a Rerun Relay."""

from __future__ import annotations

import socket

import pytest
import rerun as rr


@pytest.fixture(autouse=True)
def _require_server_feature() -> None:
    try:
        rr.RelayServerSink()
    except RuntimeError as err:
        if "not compiled with the 'server' feature" in str(err):
            pytest.skip("Rerun SDK was built without the server feature")
        raise


def test_relay_server_sink_creation() -> None:
    sink = rr.RelayServerSink(
        "127.0.0.1",
        9877,
        server_memory_limit="64MiB",
        newest_first=True,
        cors_allow_origin=["https://example.com"],
    )

    assert sink.uri == "rerun+http://127.0.0.1:9877/relay"
    assert sink == sink
    assert len({sink}) == 1
    try:
        sink.port = 1  # type: ignore[attr-defined]
    except AttributeError:
        pass
    else:
        raise AssertionError("RelayServerSink must be frozen")


def test_relay_server_sink_on_port_zero_gets_its_port_from_the_server() -> None:
    sink = rr.RelayServerSink("127.0.0.1", 0)
    hash_before = hash(sink)
    assert sink.uri == "rerun+http://127.0.0.1:0/relay"

    rec = rr.RecordingStream("rerun_example_relay_server_sink")
    rec.set_sinks(sink)

    port = int(sink.uri.removeprefix("rerun+http://127.0.0.1:").removesuffix("/relay"))
    socket.create_connection(("127.0.0.1", port)).close()

    assert hash(sink) == hash_before
    assert sink == rr.RelayServerSink("127.0.0.1", 0)


def test_relay_server_sink_rejects_a_host_name_as_bind_ip() -> None:
    rec = rr.RecordingStream("rerun_example_relay_server_sink")

    with pytest.raises(RuntimeError, match="invalid IP address syntax"):
        rec.set_sinks(rr.RelayServerSink("localhost", 0))


def test_grpc_server_sink_is_a_deprecated_alias() -> None:
    with pytest.warns(DeprecationWarning, match="RelayServerSink"):
        assert rr.GrpcServerSink is rr.RelayServerSink
