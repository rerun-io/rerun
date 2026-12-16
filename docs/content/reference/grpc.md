---
title: gRPC API
order: 925
description: The gRPC protocol that Rerun components use to talk to each other
---

Rerun components talk to each other over [gRPC](https://grpc.io/).
The protocol is defined by the `.proto` files in [`crates/store/re_protos/proto`](https://github.com/rerun-io/rerun/tree/main/crates/store/re_protos/proto), and every Rerun server, except the one of `rerun mcp`, also describes itself through [gRPC server reflection](https://grpc.io/docs/guides/reflection/).

## Servers and services

| Server                              | Default address       | Services                                                           |
| ----------------------------------- | --------------------- | ------------------------------------------------------------------ |
| Viewer (`rerun`)                    | `127.0.0.1:9876`      | `MessageRelayService`, `ViewerControlService`, `RerunCloudService` |
| Rerun Relay (`rerun --serve-relay`) | `127.0.0.1:9876`      | `MessageRelayService`                                              |
| Rerun DB Local (`rerun server`)     | `127.0.0.1:51234`     | `RerunCloudService`                                                |
| MCP server (`rerun mcp`)            | `127.0.0.1`, any port | `ReverseViewerControlService`, once the agent opens a web Viewer   |

`MessageRelayService` carries logged data between SDKs and Viewers.
It is also served under its deprecated old name, `MessageProxyService`.
The SDKs and the Viewer still call the old name, so that they can connect to servers from before Rerun 0.47.
`ViewerControlService` drives a running Viewer, and is what the [MCP server](../agents/mcp.md) uses.
`ReverseViewerControlService` controls a web Viewer (which cannot serve gRPC).
The web Viewer subscribes to `ReverseViewerControlService`, and receives viewer control requests on that stream.
`RerunCloudService` is the catalog and query API that `rerun.catalog.CatalogClient` speaks.
It is served by two different catalogs:

* The Viewer serves its *internal catalog*: the recordings currently loaded in that Viewer.
  It only accepts connections from the local machine, like `ViewerControlService`.
* `rerun server` serves a catalog of the `.rrd` files and tables it was started with, for any client that can reach it.

## Who calls what

The diagrams below show common setups: which processes run, which services each process serves, and which services it calls.
The [`save` and `stdout` modes](../log/sinks-and-modes.md#operating-modes) write to a file or a pipe, and use no gRPC.

<img class="diagram" src="https://static.rerun.io/207ad4656bd7462cf5ad4aba890083c730a3ba1d_diagram-grpc-legend.svg" alt="Legend of the gRPC diagrams: a bright frame is a process, a dotted frame is a connection or the server that accepts it, a box is a service client or a service server, and an arrow is a request from client to server">

### Logging to a spawned Viewer

`rr.spawn()` starts a Viewer, and the logging sink streams to it.
`rr.connect_grpc()` makes the same connection to a Viewer that is already running.
`rr.Viewer` sends tables and control requests over a connection of its own, and `CatalogClient` uses the Viewer's internal catalog.

<img class="diagram" src="https://static.rerun.io/b302634a4b03aa5484f1eebaf30e8366a950e135_diagram-grpc-sdk-viewer.svg" alt="A Python script spawns a Viewer. Its logging sink calls WriteMessages, rr.Viewer calls WriteTable and ViewerControl over one connection, and CatalogClient uses the internal catalog. All of them reach the Viewer's gRPC server on port 9876, which serves MessageRelayService, ViewerControlService, and RerunCloudService">

### Relaying through a Rerun Relay

`rerun --serve-relay` runs a Rerun Relay without a Viewer.
Scripts write to it, and any number of Viewers read from it, for example with `rerun --connect rerun+http://127.0.0.1:9876/relay`.
`rr.serve_relay()` runs the same relay inside your script, which is how [remote viewing](../log/remote-viewing.md) works.

<img class="diagram" src="https://static.rerun.io/5f67ede5a4f26361182d2ec9ea77635ad201adaa_diagram-grpc-relay.svg" alt="A Rerun Relay started with rerun --serve-relay relays log data. A Python script calls WriteMessages on its MessageRelayService after rr.connect_grpc(), and a Viewer started with rerun --connect calls ReadMessages on it">

### Serving a web Viewer

[`rr.serve_relay()`](../log/sinks-and-modes.md#serve_relay) serves `MessageRelayService` from your script, and returns its URL.
`rr.serve_web_viewer(connect_to=url)` serves the web Viewer app, and opens it in a browser, connected to that URL.
`rerun --web-viewer recording.rrd` works the same way, with the `rerun` process in place of your script.

The web Viewer serves no gRPC services, so `rr.Viewer` cannot control it.
To control a web Viewer, [embed it in your page](../integrations/embed-web.md#reading-and-driving-the-viewer) and use its JavaScript API, or [let `rerun mcp` control it](#controlling-a-web-viewer-from-a-coding-agent).

<img class="diagram" src="https://static.rerun.io/28d2f22413871b23da1141794e71725ecdd41c32_diagram-grpc-web-viewer.svg" alt="A Python script serves a web Viewer. The browser loads the web Viewer app over HTTP from port 9090, served by rr.serve_web_viewer(). The web Viewer then calls ReadMessages over gRPC-Web on the script's MessageRelayService on port 9876, started by rr.serve_relay(), which rr.log() writes to in process">

### Driving a Viewer from a coding agent

A coding agent starts the [MCP server](../agents/mcp.md), `rerun mcp`, which drives a running Viewer through `ViewerControlService`.
Its catalog tools use the Viewer's internal catalog, unless you point them at another catalog, for example with `--catalog-url`.

<img class="diagram" src="https://static.rerun.io/28e583455e5f0982881ca1b4c75e3adf3477d886_diagram-grpc-mcp.svg" alt="A coding agent starts rerun mcp and talks MCP to it over stdio. rerun mcp calls ViewerControl and EguiInspect on the Viewer's ViewerControlService over one connection, and uses the Viewer's internal catalog over another">

### Controlling a web Viewer from a coding agent

The agent calls the `viewer_open_web` tool of `rerun mcp`, which then serves `ReverseViewerControlService` on a free port of `127.0.0.1`, and returns a link to the web Viewer.
When you open the link, the web Viewer calls `Subscribe` over gRPC-Web, with a secret from the link.
`rerun mcp` sends each request of `ViewerControlService` on that stream, and the web Viewer sends back each answer with `Respond`.

<img class="diagram" src="https://static.rerun.io/eaf3e4a891cc4cdbdbb151ae3f6b97e66437f7e7_diagram-grpc-mcp-web-viewer.svg" alt="A coding agent starts rerun mcp and talks MCP to it over stdio. Once the agent calls viewer_open_web, rerun mcp serves ReverseViewerControlService on 127.0.0.1. The web Viewer that the user opens from the link calls Subscribe on it over gRPC-Web, gets the requests of ViewerControlService on that stream, and sends back each answer with Respond">

### Using a catalog

The Viewer, the web Viewer, and `CatalogClient` all use the same catalog API: `RerunCloudService`.
Rerun DB serves it over HTTPS, and Rerun DB Local (`rerun server`) on port 51234 by default.

<img class="diagram" src="https://static.rerun.io/5a0ccafc1ae8a685296bbb009f2fd7234fe9603c_diagram-grpc-rerun-db.svg" alt="A Viewer, a web Viewer over gRPC-Web, and rr.catalog.CatalogClient in a Python script each call the catalog API of RerunCloudService, served by Rerun DB over HTTPS, or by Rerun DB Local (rerun server) on port 51234">

## Catalog connections through HTTP proxies

The desktop Viewer and the Python SDK connect to catalogs with native gRPC.
Some HTTP proxies may not support forwarding native gRPC, even when the browser Viewer works through them.
To work around this, set `RERUN_FORCE_GRPC_WEB=1` before starting the desktop Viewer or Python process to use gRPC-Web for all its catalog requests.

## Server reflection

Reflection lets generic gRPC tooling discover the services and message types of a live server, without access to the `.proto` files.
Both the `v1` and the `v1alpha` reflection protocols are served.

Using [`grpcurl`](https://github.com/fullstorydev/grpcurl):

```sh
# Which services does this address speak?
grpcurl -plaintext 127.0.0.1:9876 list

# Describe a service, or a message type:
grpcurl -plaintext 127.0.0.1:9876 describe rerun.cloud.v1alpha1.RerunCloudService
grpcurl -plaintext 127.0.0.1:9876 describe rerun.cloud.v1alpha1.FindEntriesRequest

# Call a method:
grpcurl -plaintext -d '{}' 127.0.0.1:9876 rerun.cloud.v1alpha1.RerunCloudService/FindEntries
```

`list` names only the services the address serves.
`describe` knows the whole Rerun protocol, including message types of services the address does not serve.
