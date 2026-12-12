# WLC (Wirelink Compiler)

[简体中文主页 (Simplified Chinese)](README.md) · [Wirelink Repository](https://github.com/starwey604/wirelink/blob/main/README-en.md) · [Codegen guide](docs/codegen.md) · [SDK guide](docs/sdk.md)

WLC validates single-file Wirelink schemas (`.wl`) containing messages, RPCs, and node declarations, generating allocation-free ISO C11 codecs and typed node endpoints, plus installable C++20 / Python 3.10+ client SDKs.

WLC **1.0.0** generates C for Wirelink 1.x, minimum 1.0.0. See [version compatibility](docs/codegen.md#version-compatibility).

- Fields are required by default (no `has_*` presence flags); only `optional` and `optional packed` generate presence members.
- Nodes default to `handlers = static`, `framing = native`, `codec = schema_v1`, and `timeout_ms = 500`.
- `wlc compile` emits one `<stem>.h/.c` pair and `<stem>_manifest.json`. Zero nodes emit pure codecs; one node is auto-selected; multiple nodes require `--node <name>` or `--all-nodes`. Legacy `--profile` and `compile-kernel` have been removed.

Please read [WLC README (简体中文)](README.md) or [Wirelink (简体中文)](https://github.com/starwey604/wirelink) for the full Chinese documentation.

## Choose an SDK transport

`wlc sdk` defaults to UDP. Select `serial`, `usb_bulk`, or `usb_ctrl` with `--transport`. For configuration or low-rate RPCs on a USB device with no spare endpoints:

```sh
wlc sdk ../wirelink/examples/01_rpc/arm_control.wl --node controller \
  --transport usb_ctrl --name arm_control --out-dir build/arm-usb-sdk
```

This example assumes a sibling Wirelink checkout. Zephyr exposes a zero-endpoint `FF/57/43` interface on EP0, standalone or composite, with no extra PMA. Each transfer carries one native frame (default device limit: 256 B including the 4 B header). Install libusb-1.0 and build Wirelink with `WIRELINK_BUILD_USB_CTRL_ADAPTER=ON` and `WIRELINK_BUILD_CPP_BINDINGS=ON`. Connect with `Client.connect(UsbCtrl())` in Python. See the [SDK guide](docs/sdk.md).

## Send up to N elements without allocating

`repeated CanFrame frames<16> @id(1);` generates `size_t frames_count;` and
`can_frame_t frames[16];`. Set the count and fill that many elements. Zero
sends nothing; each active element has its own Schema-v1 tag, just like an
unbounded `repeated` field. By contrast, `packed float32 axes[3]` always
contains exactly three elements under one tag.

In `repeated bytes<64> chunks<8>`, each of up to eight chunks holds up to
64 bytes. Strings work the same way, with lengths in UTF-8 bytes. Node routes
require a finite bound for every element, including nested messages.
C++ SDKs expose a vector and Python SDKs a tuple (empty by default).
Positional-v1 does not support repeated fields. Changing the count bound is
a schema compatibility change.

## Give a node an exclusive lease

For a declared RPC `Read`, a pair can request and cap a lease independently:

```wl
node host   { lease_ms = 500; call Read; }
node device { lease_ms = 300; serve Read; }
```

Here the client and server negotiate 300 ms. Omit `lease_ms` for stateless operation; otherwise use 1–2147483647 ms. WLC infers the role from the RPC direction. If the node both calls and serves, or does neither, set `session_role = client;` or `session_role = server;`.

With static handlers, implement `device_on_session_close` for the server. Override it with `on_session_close = symbol;`, or request an open callback with `on_session_open = symbol;`. Static clients need no callbacks by default. Dynamic nodes take both callbacks in their handler table instead. In the generated Python SDK, `Udp(..., connect_timeout=0.5)` waits up to half a second for the lease; `None` selects the lease-based default.

## Fit a node to its transport

Run `wlc plan bus.wl --all-nodes --max-payload 64 --max-route-id 2047` to check both directions before generating C. The payload limit counts bytes **after** the four-byte canonical header: ordinary message bodies, eight bytes of metadata plus each RPC body, 12 bytes for an RPC error, or eight bytes for session control. If the link carries the canonical header in-band, budget for those four bytes separately.

| Node setting | Default | Effect |
| --- | --- | --- |
| `max_payload` | `2048` | Accept 1–2048 post-header bytes; reject a route whose worst case exceeds the limit. |
| `max_route_id` | `65535` | Bound message and RPC request/response IDs to 1–65535. Leased sessions require at least 5: the server sends REJECT and the client receives it. |
| `rx_slots` | `2` | Allocate 2, 4, or 8 receive buffers with one length and sequence record per buffer. |
| `tx_reply_slots` | `3` | Reserve 1 or 3 reply buffers and TX records shared across all `serve` routes. Nodes without `serve` allocate none. |
| `tx_msg_slots` | `1` | Reserve 1, 2, or 4 ordinary-message slots shared across send routes. Nodes without send routes allocate none. |
| `msg_policy` | `block` | Return backpressure when full. Select `overwrite` to replace the oldest queued ordinary message; a frame leased to the driver is never replaced. |
| `tx_priority` | `fifo` | Select `rpc_first` to submit queued requests and replies before ordinary messages, preserving order within each class. Session control goes first in either mode. |
| `rx_unit_align` | `1` | Round the RX slot stride up to a multiple of 1, 32, 64, or 512 bytes. Set `WL_NODE_BUFFER_ALIGN` for base-address alignment. |

For serialized requests or a half-duplex link, set `tx_reply_slots = 1;`. The next request waits in RX until the previous reply drains, before its handler runs. This saves two TX records and two reply buffers (512 B of buffers at a 256 B stride). Only nodes with `call` routes allocate the four outgoing call records.

Override settings on `compile`, `plan`, and `inspect` with hyphenated flags such as `--tx-reply-slots 1` or `--tx-msg-slots 2`. CMake uses `TX_REPLY_SLOTS 1` or `TX_MSG_SLOTS 2`. Plans and generated manifests omit `tx_reply_slots` at its default.

For a length-prefixed stream or a padded SPI block, `framing = length16_crc16;` adds four bytes: a two-byte little-endian canonical length and a two-byte big-endian CRC-16/CCITT-FALSE over the prefix and frame. Only the block decoder ignores padding and treats zero length as idle.

## Quick Build & Test

```sh
cargo build --release --locked
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --locked
```

The generated-C tests use the containing Wirelink checkout or a sibling `wirelink/` checkout. For a different layout, set `WIRELINK_SOURCE_DIR` to the Wirelink source root.

[ISC License](LICENSE)
