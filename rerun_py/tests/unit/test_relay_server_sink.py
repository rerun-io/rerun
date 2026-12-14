"""Tests for the descriptor of the sink that hosts a Rerun Relay."""

from __future__ import annotations

import pytest
import rerun as rr


def test_relay_server_sink_creation() -> None:
    try:
        rr.RelayServerSink()
    except RuntimeError as err:
        if "not compiled with the 'server' feature" in str(err):
            pytest.skip("Rerun SDK was built without the server feature")
        raise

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


def test_grpc_server_sink_is_a_deprecated_alias() -> None:
    with pytest.warns(DeprecationWarning, match="RelayServerSink"):
        assert rr.GrpcServerSink is rr.RelayServerSink
