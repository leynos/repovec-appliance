# repovec-mcpd architecture

This document records the internal structure of `repovec-mcpd`, the ports it
owns, and the reuse policy for each. It supplements
[the technical design](repovec-appliance-technical-design.md) and
[ADR 0003](adrs/adr-0003-mcp-transport-baseline.md). Roadmap item 4.1.1
delivers the transport foundation; the shipped composition stays closed until
authentication, Origin policy, and a real backend are wired by items 4.1.2,
4.1.3, 4.2, and 4.3.

## Module layout

| Module        | Responsibility                                                                                                                                     | May use                                                |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------ |
| `application` | Owns the ports and their vocabulary: `Admission`, `ToolBackend`, `Caller`, `CallContext`, `RequestHead`, `Denial`, `BackendError`, progress types. | RMCP protocol model types; no HTTP, Tower, or Axum.    |
| `server`      | Implements RMCP's `ServerHandler` over `ToolBackend`, advertises tools only, and reads the admitted caller from the request.                       | RMCP service and model types; Axum's `http` re-export. |
| `transport`   | Builds the Axum router, applies admission before the protocol service, maps denials to statuses, and owns listener and shutdown wiring.            | Axum, Tower, RMCP transport, Tokio.                    |
| `composition` | Runs synchronous startup checks, then the serving runtime; supplies the closed production policies or injected test fakes.                         | All of the above.                                      |
| `testing`     | Test fakes for the ports, compiled only for unit tests or with `test-support`.                                                                     | The application ports and RMCP model types.            |

_Table 1: Module responsibilities and permitted dependencies._

The dependency direction is one-way: `server` and `transport` depend on
`application`; the application modules never depend on an adapter.

`transport` builds the router, wraps the RMCP service in the admission
middleware, binds the listener, and exposes `Endpoint`, `ServeSettings`, and
`serve`. `composition` runs the synchronous startup checks before building the
runtime, then serves the closed shipping composition through `serve_closed`.
Neither module offers a switch that opens admission.

## Ports

### `Admission`

`Admission::admit` receives an application-owned `RequestHead` and returns
either a `Caller` or a `Denial`. It runs before the request body is read, so it
sees only the method, path, and headers.

- **Ownership.** The application layer owns the trait; `transport` calls it and
  maps `Unauthorized`, `Forbidden`, and `Unavailable` to `401`, `403`, and
  `503`.
- **Ordering.** Closed production admission takes precedence over every other
  `/mcp` outcome. In an open test composition, Origin policy precedes
  authentication; both are policies behind this port, not additional ports.
- **Reuse.** Implement this trait only for a policy that decides request
  admission. Do not use it for per-tool authorization, which belongs at
  `ToolBackend::call` where the caller and arguments are available.

`ClosedAdmission` is the shipped policy and refuses every request. There is no
configuration switch that opens the endpoint.

### `ToolBackend`

`ToolBackend` supplies the tool catalogue and executes tool calls for one
caller. Both methods receive the `Caller`; `call` also receives the request's
`CallContext`.

- **Ownership.** The application layer owns the trait; the grepai bridge of
  item 4.2 will implement it. Tests implement it with the shared `FakeBackend`.
- **Model.** RMCP's `Tool`, `CallToolRequestParams`, and `CallToolResult` are
  the shared MCP vocabulary, as ADR 0003 permits. Do not introduce a second
  tool model only to translate it back.
- **Errors.** `BackendError` is semantic. `InvalidRequest` becomes a
  caller-visible tool error; `Unavailable` and `Internal` become JSON-RPC
  internal errors. A failure never becomes a successful result.
- **Dyn-compatibility.** The trait uses `impl Future + Send` returns and is
  used through a generic parameter. RMCP's service is generic over its handler,
  so no trait object is needed.

### `Caller`

`Caller` is opaque: it can be constructed only by admission. Test fakes use
`Caller::for_test`, which exists only with the `test-support` feature. A
trybuild compile-fail contract proves that an external crate cannot build one
with a struct literal or call the crate-private `admitted` constructor, and a
fixture built from its own workspace proves that `for_test` is unavailable when
`test-support` is off; the dev-dependency that enables the feature for this
package's tests cannot leak into that fixture's build. Every backend call
receives the caller, so item 4.2.2 can authorize tool arguments instead of
trusting them. Item 4.3 will extend it with the authorized corpus scope without
changing the port.

### `CallContext`

`CallContext` carries the request's cancellation signal and progress sink. It
is constructed by `server` from the RMCP request context and passed by value,
so a backend can move it into concurrent work.

- Cancellation is a `tokio::sync::watch` channel, not a transport type, so the
  application layer does not depend on RMCP or `tokio-util`.
- Progress updates are application values; `server` implements `ProgressSink`
  over the RMCP peer. A backend can report progress without depending on RMCP.
- Item 4.1.2 propagates cancellation more fully without changing this shape.

### `RequestHead`

`RequestHead` is an application-owned view of the method, path, and headers. It
omits non-UTF-8 header values; a policy that must distinguish those extends the
type deliberately rather than reading HTTP types directly. Headers follow the
transport's iteration order, not a wire-order guarantee, and duplicate names
are retained rather than collapsed. Admission spans and events record only a
fixed method class (`GET`, `POST`, `DELETE`, or `OTHER`) and the `/mcp` path
class, never the client's raw method token.

## Test fakes and injection

`testing` provides `AcceptingAdmission`, `HeaderAdmission`, `DenyingAdmission`,
and `FakeBackend`. Integration tests enable the `test-support` feature through
this crate's dev-dependency on itself.

- The fakes record calls, catalogue requests, and cancellations, so a test can
  prove that admission ran before the backend and that concurrent requests
  reached their own callers.
- `FakeBackend::with_delay` makes a call wait; cancellation while waiting is
  recorded. Shutdown tests use it to prove that an open response stream ends.
- Production code must not use the fakes. The production composition supplies
  `ClosedAdmission` and never constructs a reachable backend.

## Capabilities and protocol surface

The handler advertises tools only. Resources, prompts, list-change
notifications, the tasks extension, and every other extension stay
unadvertised. The advertised revisions are 2026-07-28 and the earlier
Streamable HTTP revisions 2025-03-26, 2025-06-18, and 2025-11-25. The removed
2024-11-05 HTTP+SSE transport is not offered.

The listener binds loopback, and the POST body limit is 1 MiB. Request
deadlines, concurrency limits, Origin policy, tokens, and the grepai bridge
belong to their own roadmap items.

## Adding or changing a port

Sweep the workspace for equivalent behaviour first. A new port must simplify
the current change or have a concrete reuse case, and this document must record
its scope, permitted call sites, and composition rules. A change to the
protocol foundation, the legacy compatibility range, or the fail-closed
delivery boundary requires an ADR amendment and renewed approval.

## Trace links

```plaintext
ROADMAP-4.1.1 -> TDD-MCP-TRANSPORT -> ADR-0003 -> application/server/transport -> contract tests
ROADMAP-4.1.2 -> CallContext cancellation and request ownership
ROADMAP-4.1.3 -> Admission Origin policy
ROADMAP-4.2   -> ToolBackend grepai bridge
ROADMAP-4.3   -> Caller authorized scope and tokens
```
