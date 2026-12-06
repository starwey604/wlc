# WLC (Wirelink Compiler)

[简体中文主页 (Simplified Chinese)](README.md) · [Wirelink Repository](../README-en.md) · [Codegen guide](docs/codegen.md) · [SDK guide](docs/sdk.md)

WLC validates single-file Wirelink schemas (`.wl`) containing messages, RPCs, and node declarations, generating allocation-free ISO C11 codecs and typed node endpoints, plus installable C++20 / Python 3.10+ UDP client SDKs. WLC and Wirelink use development version **0.0.99**. Generated C uses **codegen contract 1**, and the SDK binding source API is revision **3**.

- Fields are required by default (no `has_*` presence flags); only `optional` and `optional packed` generate presence members.
- Nodes default to `handlers = static`, `framing = native`, `codec = schema_v1`, and `timeout_ms = 500`.
- `wlc compile` emits one `<stem>.h/.c` pair and `<stem>_manifest.json`. Zero nodes emit pure codecs; one node is auto-selected; multiple nodes require `--node <name>` or `--all-nodes`. Legacy `--profile` and `compile-kernel` have been removed.

Please read [WLC README (简体中文)](README.md) or [Wirelink (简体中文)](../README.md) for the full Chinese documentation.

## Give a node an exclusive lease

For a declared RPC `Read`, a pair can request and cap a lease independently:

```wl
node host   { lease_ms = 500; call Read; }
node device { lease_ms = 300; serve Read; }
```

Here the client and server negotiate 300 ms. Omit `lease_ms` for stateless operation; otherwise use 1–2147483647 ms. WLC infers the role from the RPC direction. If the node both calls and serves, or does neither, set `session_role = client;` or `session_role = server;`.

With static handlers, implement `device_on_session_close` for the server. Override it with `on_session_close = symbol;`, or request an open callback with `on_session_open = symbol;`. Static clients need no callbacks by default. Dynamic nodes take both callbacks in their handler table instead. In the generated Python SDK, `Udp(..., connect_timeout=0.5)` waits up to half a second for the lease; `None` selects the lease-based default.

## Quick Build & Test

```sh
cargo build --release --locked
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
```

The generated-C tests use the containing Wirelink checkout or a sibling `wirelink/` checkout. For a different layout, set `WIRELINK_SOURCE_DIR` to the Wirelink source root.
