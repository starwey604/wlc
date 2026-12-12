# Build and use an owning SDK

[中文](sdk-cn.md) · [Code generation](codegen.md)

Generate an installable C++20 client and typed Python sync/async package from a single `.wl` schema:

```sh
wlc sdk device.wl --node host --name device --package-version 1.0.0 --out-dir sdk
cmake -S sdk -B build/sdk -DCMAKE_PREFIX_PATH=/path/to/wirelink-install
cmake --build build/sdk --parallel
```

Use [compatible WLC and Wirelink versions](codegen.md#version-compatibility). The SDK author chooses the package version independently. Pass `--node` when multiple nodes declare client routes; if no explicit client node exists, `wlc sdk` synthesizes one from top-level `rpc` declarations. WLC generates a static-handler client, supplies per-call completions, and binds the selected transport with `<node>_bind_instance`.

## Choose a transport and message routes

`--transport udp` (default) uses native frames; `serial` uses COBS/CRC16;
`usb_bulk` uses native frames with RX slots rounded to a multiple of 512 bytes.
`usb_ctrl` uses one native frame per EP0 transfer, without bulk alignment.
Build Wirelink with `WIRELINK_BUILD_USB_CTRL_ADAPTER=ON`, C++ bindings and libusb-1.0.
Use `UsbCtrl(serial_number="...")` or `wirelink::UsbCtrlOptions` to narrow discovery.
The default device accepts 256-byte frames (252 bytes after the native header);
larger schemas require a matching device MTU, up to 512 bytes.
The Python options are `Udp`, `Serial`, `UsbBulk` and `UsbCtrl`, respectively.
C++ also accepts `wirelink::TransportOptions` for a transport that supports the
generated framing. The stock SPI adapter requires length16_crc16.

A client node can mix calls, sends and receives, or use just one of them.
For `send Sample`, call `client.send_sample(values=[1, 2])` or pass an owned
dataclass to `send_sample_message`. For `recv Sample`, use `recv_sample`,
`try_recv_sample`, or `async for sample in client.iter_sample()`. Each route
retains the latest 64 messages and counts displaced items in `recv_sample_dropped()`.
Buffered messages drain before `ClosedError`; receive deadlines raise `RpcTimeoutError`.

## Build native libraries or a Python wheel

Install Wirelink with `WIRELINK_BUILD_CPP_BINDINGS=ON`. This enables the host runtime, UDP adapter, platform and position-independent code. Generated C ships inside the SDK source package, so building it needs no Rust/WLC checkout. CMake defaults `<NAME>_BUILD_PYTHON=OFF`; wheel packaging enables it, and `BUILD_TESTING` controls hand-written tests. See the generated README for exact package commands and the [Calculator guide](https://github.com/starwey604/wirelink/blob/main/examples/06_bindings/GUIDE.md) for a runnable C service and Python tests.

For a serial or USB bulk SDK, enable the matching Wirelink adapter when installing
Wirelink. Before the generated project's `find_package`, supply its matching
backend target just as for an [installed transport component](https://github.com/starwey604/wirelink/blob/main/site/src/content/docs/concepts/wlc-and-cmake.mdx).
For a standalone SDK or wheel, use a CMake project include. For example, for
a serial SDK named `device`, put the following in `backend.cmake`:

```cmake
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
# For USB bulk, also set ASTRIAL_ENABLE_USB to ON.
add_subdirectory("/path/to/matching/astrial" backend EXCLUDE_FROM_ALL)
```

Pass `-DCMAKE_PROJECT_DeviceSdk_INCLUDE=/absolute/path/to/backend.cmake` to
CMake (or `-Ccmake.define.CMAKE_PROJECT_DeviceSdk_INCLUDE=/absolute/path/to/backend.cmake`
to the Python build frontend). Build static backends for wheels.

CMake checks the Wirelink major and minimum minor from `generated/<name>_manifest.json` against the installed package. Both this manifest and `wlc-sdk-manifest.json` identify the client after transport and handler selection. Rebuild WLC after changing compiled-in templates before regenerating. `--overwrite` replaces generated files only; keep custom tests and guides outside that inventory.

## Share the native owner, retain results

C owns atomic port storage, the generated `<name>.h/.c` node state, and typed callbacks; C++ `Session` queues owner commands and drives waiting and transport I/O. Sync and async calls share **four native call slots**; `AsyncClient` additionally bounds **eight undelivered operations**, not eight native calls. The host command queue holds 32 entries, drained in batches of at most 8. Admission snapshots the request before returning; a failed admission creates no call or terminal callback.

`Operation<T>` is copyable. Dropping it does not cancel the call, and its owned response/error can outlive the client. C++ timeouts are milliseconds in `1..INT32_MAX`; Python timeouts are seconds rounded up to milliseconds (max `2147483.647`). Both include owner-command queue time. Do not block or destroy the `Session` from an owner callback.

Close settles pending calls with `ClosedError`; explicit operation cancel produces `CancelledError`; an `asyncio` task cancel raises `asyncio.CancelledError` and requests native cancellation; expiry raises `RpcTimeoutError`; business rejection preserves signed `status`. Python errors expose `kind`, `status`, `outcome`, `os_error`, `os_message`; C++ `Error` holds `kind`, `completion`, and `system_error`. Local cancel/timeout cannot undo remote effects.

## Keep Python execution off the owner

Blocking Python waits release the GIL. `AsyncClient` uses one bounded completion worker and `asyncio` futures; no Python callback runs on the native owner. Use `with Client.connect(...)` or `async with AsyncClient.connect(...)` for deterministic close/join. Stateless clients open local I/O immediately. For a client with `lease_ms`, connect waits for the server to acknowledge the lease. Set `Udp(..., connect_timeout=0.5)` for a half-second limit or leave it at `None` for the default.

Business values own strings/bytes/nested messages/arrays. UTF-8 bounds count bytes, NUL is valid, unknown signed enums and float bits are preserved, and optional absence stays distinct from empty/default values. Wheels privately static-link native dependencies under separate nanobind domains.

To run the compiled multi-transport SDK test on Linux, install Wirelink with
C++ bindings and the serial and USB bulk adapters, and install nanobind 3 for
`python3`. Supply the backend checkout used for that installation:

```sh
WIRELINK_ASTRIAL_SOURCE_DIR=/path/to/backend WLC_TEST_WIRELINK_PREFIX=/path/to/install \
  cargo test --test sdk compiled_transport_sdks -- --ignored
```
The test uses a UDP peer, a fresh PTY, and a nonexistent USB device selector.
If the installation also provides `Wirelink::cpp_usb_ctrl`, the test builds
the USB-control SDK and imports `Client` and `UsbCtrl` without a device.
