// SPDX-License-Identifier: ISC
mod common;
use common::wirelink_root;
use std::{fs, path::Path, process::Command};

use tempfile::tempdir;
use wlc::{SdkOptions, analyze_schema, generate_sdk, parse_schema};

const SCHEMA: &str = include_str!("fixtures/sdk/device.wl");
const SIMPLE: &str =
    "version 1; message Request @id(1) {} message Response @id(2) {} message Notice @id(3) {}";
const RPC: &str = "node host { call Call(Request) -> Response; }";

fn resolve(
    schema: &str,
    node: &str,
) -> Result<(wlc::SemanticModel, wlc::node::Node), wlc::SdkCodegenError> {
    let ast = parse_schema(&format!("{schema}\n{node}"))
        .map_err(|error| wlc::SdkCodegenError(error.to_string()))?;
    let model = analyze_schema(&ast).map_err(|error| wlc::SdkCodegenError(error.to_string()))?;
    let mut nodes = wlc::node::analyze_nodes(&ast, &model)
        .map_err(|error| wlc::SdkCodegenError(error.to_string()))?;
    assert_eq!(nodes.len(), 1);
    Ok((model, nodes.remove(0)))
}

fn sdk(schema: &str, node: &str) -> Result<wlc::GeneratedSdk, wlc::SdkCodegenError> {
    let (model, node) = resolve(schema, node)?;
    generate_sdk(
        &model,
        &node,
        &SdkOptions {
            transport: Default::default(),
            name: "device".into(),
            package_version: "0.1.0.dev1".into(),
        },
    )
}

fn write_sdk(sdk: &wlc::GeneratedSdk, directory: &Path) {
    for (name, contents) in &sdk.files {
        let path = directory.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

#[test]
fn project_is_deterministic_and_emits_one_external_client_node() {
    let generated = sdk(SCHEMA, "").unwrap();
    assert_eq!(generated, sdk(SCHEMA, "").unwrap());
    assert!(!generated.files["generated/device.c"].contains("fingerprint"));
    let (preamble, declarations) = generated.files["generated/device.h"]
        .split_once("extern \"C\" {")
        .unwrap();
    for include in ["<wirelink/node.h>", "<stdalign.h>", "<wirelink/version.h>"] {
        assert!(preamble.contains(include));
    }
    assert!(preamble.contains("#if WIRELINK_VERSION_MAJOR"));
    assert!(!declarations.contains("#include"));
    let (global, _) = generated.files["src/native.hpp"]
        .split_once("namespace device::wlc_native")
        .unwrap();
    assert!(global.contains("#include <wirelink/version.h>"));
    assert!(generated.files["generated/device.h"].contains("device_node_t"));
    assert!(generated.files["generated/device.h"].contains("device_call_get_info_ex"));
    assert!(
        generated
            .files
            .keys()
            .all(|path| !path.contains("_kernel."))
    );
    assert!(
        generated.files["src/client.cpp"]
            .contains("device_bind_instance(owner.get(), instance, transport)")
    );
    assert!(!generated.files["src/values.hpp"].contains("has_enabled"));
    assert!(generated.files["src/values.hpp"].contains("has_label"));
    assert!(generated.files.contains_key("python/device_sdk/py.typed"));
    assert!(generated.files["wlc-sdk-manifest.json"].contains("python/device_sdk/__init__.py"));
    assert!(generated.files["cmake/DeviceSdkConfig.cmake.in"].starts_with("@PACKAGE_INIT@"));
    assert!(!generated.files["cmake/DeviceSdkConfig.cmake.in"].contains("RPC_LAYOUT_ENABLE"));
    assert!(!generated.files["README.md"].contains("RPC_LAYOUT_ENABLE"));
    assert!(generated.files["README.md"].contains("DEVICE_BUILD_PYTHON=ON"));
    assert!(generated.files["README.md"].contains("with `ClosedError`"));
}

#[test]
fn rejects_unsupported_nodes_before_emission() {
    for (node, diagnostic) in [
        (
            "node host { lease_ms=30; session_role=server; call Call(Request)->Response; }",
            "SDK generation requires a client session role",
        ),
        ("node host {}", "at least one call, send, or recv route"),
        (
            "node host { serve Call(Request) -> Response; }",
            "service handlers",
        ),
        (
            "node host { framing = cobs_crc16; call Call(Request) -> Response; }",
            "framing",
        ),
        (
            "node host { serve Call(Request) -> Response; call Call; }",
            "service handlers",
        ),
    ] {
        assert!(
            sdk(SIMPLE, node)
                .unwrap_err()
                .to_string()
                .contains(diagnostic)
        );
    }
}

#[test]
fn stream_only_clients_select_their_layout_and_default_handler() {
    use wlc::SdkTransport::{Serial, Udp, UsbBulk, UsbCtrl};
    for routes in [
        "send Notice;",
        "recv Notice = app_handler;",
        "send Notice; recv Notice;",
    ] {
        let (model, node) = resolve(SIMPLE, &format!("node host {{ {routes} }}")).unwrap();
        for transport in [Udp, Serial, UsbBulk, UsbCtrl] {
            let options = SdkOptions {
                name: "device".into(),
                transport,
                ..Default::default()
            };
            let generated = generate_sdk(&model, &node, &options).unwrap();
            assert!(
                !generated
                    .files
                    .contains_key("licenses/readerwriterqueue.txt")
            );
            assert_eq!(
                generated.files.contains_key("licenses/asio.txt"),
                transport == Serial
            );
            assert_eq!(
                generated.files.contains_key("licenses/libusb.txt"),
                matches!(transport, UsbBulk | UsbCtrl)
            );
            assert_eq!(
                generated
                    .files
                    .contains_key("licenses/serial-usb-backend.txt"),
                matches!(transport, Serial | UsbBulk)
            );
            if transport == UsbCtrl {
                assert!(generated.files["CMakeLists.txt"].contains("Wirelink::cpp_usb_ctrl"));
                assert!(generated.files["src/client.cpp"].contains("wirelink::connect_usb_ctrl"));
                assert!(
                    generated.files["python/device_sdk/_runtime.py"].contains("class UsbCtrl:")
                );
            }
            let outer: serde_json::Value =
                serde_json::from_str(&generated.files["wlc-sdk-manifest.json"]).unwrap();
            let inner: serde_json::Value =
                serde_json::from_str(&generated.files["generated/device_manifest.json"]).unwrap();
            assert!(inner["identity"]["node"].is_string());
            assert_eq!(outer["identity"], inner["identity"]);
            let source = &generated.files["generated/device.c"];
            assert!(!source.contains("app_handler"));
            assert_eq!(source.contains("WL_NODE_COBS_CRC16"), transport == Serial);
            assert_eq!(
                generated.files["generated/device.h"].contains("DEVICE_RX_UNIT_SIZE 512U"),
                transport == UsbBulk
            );
            assert_eq!(
                source.contains("device_on_notice(self, &message)"),
                routes.contains("recv")
            );
        }
    }
    let (model, node) =
        resolve(SIMPLE, "node host { framing = cobs_crc16; recv Notice; }").unwrap();
    for transport in [Udp, Serial, UsbBulk, UsbCtrl] {
        assert_eq!(
            generate_sdk(
                &model,
                &node,
                &SdkOptions {
                    transport,
                    ..Default::default()
                }
            )
            .is_ok(),
            transport == Serial
        );
    }
}

#[test]
fn rejects_unbounded_and_oversized_messages_with_a_diagnostic() {
    for (field, diagnostic) in [
        ("optional string label @id(1);", "finite encoded bound"),
        ("repeated uint32 values @id(1);", "finite encoded bound"),
        ("required bytes<2048> data @id(1);", "2048-byte"),
    ] {
        let schema =
            format!("version 1; message Request @id(1) {{ {field} }} message Response @id(2) {{}}");
        assert!(
            sdk(&schema, RPC)
                .unwrap_err()
                .to_string()
                .contains(diagnostic)
        );
    }
}

#[test]
fn rejects_public_names_that_collide_after_mapping() {
    for (schema, node) in [
        (
            SIMPLE,
            "node host { recv Notice; call RecvNoticeDropped(Request) -> Response; }",
        ),
        (
            SIMPLE,
            "node host { recv Notice; call PushNotice(Request) -> Response; }",
        ),
        (
            SIMPLE,
            "node host { send Notice; call SendNoticeMessage(Request) -> Response; }",
        ),
        ("message UsbCtrl @id(1) {}", "node host { send UsbCtrl; }"),
        ("message UsbBulk @id(1) {}", "node host { send UsbBulk; }"),
        ("message Serial @id(1) {}", "node host { recv Serial; }"),
        (
            "version 1; enum DeviceSdkCall @id(7) { X = 0; } message Request @id(1) {} message Response @id(2) {}",
            RPC,
        ),
        (SIMPLE, "node host { call Cancel(Request) -> Response; }"),
        (
            "version 1; message Request @id(1) {} message Response @id(2) {} message Notice @id(3) {} message Reply @id(4) {}",
            "node host { call Call(Request) -> Response; call CallSubmit(Notice) -> Reply; }",
        ),
        (
            "version 1; message AsyncClient @id(3) {} message Request @id(1) {} message Response @id(2) {}",
            RPC,
        ),
        (
            "version 1; message Request @id(1) {} message Response @id(2) {} message Notice @id(3) {} message Reply @id(4) {}",
            "node host { call Call(Request) -> Response; call CallAsync(Notice) -> Reply; }",
        ),
        (
            "version 1; message Client @id(3) {} message Request @id(1) {} message Response @id(2) {}",
            RPC,
        ),
        (
            "version 1; message Request @id(1) { optional int32 value @id(1) [default = 1]; optional int32 value_or_default @id(2); } message Response @id(2) {}",
            RPC,
        ),
        (
            "version 1; message Request @id(1) { optional int32 from @id(1); optional int32 from_ @id(2); } message Response @id(2) {}",
            RPC,
        ),
        (SIMPLE, "node host { call Close(Request) -> Response; }"),
    ] {
        assert!(
            sdk(schema, node)
                .unwrap_err()
                .to_string()
                .contains("collision")
        );
    }
}

#[test]
fn rejects_unsafe_project_options() {
    let (model, node) = resolve(SIMPLE, RPC).unwrap();
    for name in [
        "../escape",
        "bad-name",
        "Upper",
        "_private",
        "class",
        "std",
        "",
        "a__b",
    ] {
        assert!(
            generate_sdk(
                &model,
                &node,
                &SdkOptions {
                    transport: Default::default(),
                    name: name.into(),
                    package_version: "1.0.0".into()
                }
            )
            .is_err()
        );
    }
    for version in [
        "1",
        "1.0",
        "01.0.0",
        "1.0.0\n",
        "1.0.0.dev",
        "1.0.0;evil",
        "1.0.0.dev1.dev2",
    ] {
        assert!(
            generate_sdk(
                &model,
                &node,
                &SdkOptions {
                    transport: Default::default(),
                    name: "device".into(),
                    package_version: version.into()
                }
            )
            .is_err()
        );
    }
}

#[test]
fn cpp_values_round_trip_through_the_real_c_codec() {
    let directory = tempdir().unwrap();
    let schema = format!("{SCHEMA}\n{}", include_str!("fixtures/sdk/batch.wl"));
    let sdk = sdk(&schema, "").unwrap();
    write_sdk(&sdk, directory.path());
    fs::write(
        directory.path().join("test.cpp"),
        include_str!("fixtures/sdk/values.cpp"),
    )
    .unwrap();
    fs::write(
        directory.path().join("bridge_test.c"),
        include_str!("fixtures/sdk/bridge.c"),
    )
    .unwrap();
    let python = Command::new("python3")
        .arg("-c")
        .arg(
            r#"
import sys, types
native = types.ModuleType("device_sdk._native")
native.core_version = "test"
sys.modules[native.__name__] = native
from device_sdk import CanBatch, CanFrame, Mode
frame = CanFrame(42, b"abc")
batch = CanBatch(0, frames=[frame, frame], faults=range(2), modes=[1],
                tags=["电", ""], chunks=[b"", bytearray(b"abc")], samples=[1.5], flags=[True])
assert CanBatch(0).frames == () and batch.frames == (frame, frame)
assert batch.modes == (Mode.MODE_ACTIVE,) and batch.chunks == (b"", b"abc")
assert batch._to_native()[0] == ((42, b"abc"), (42, b"abc"))
assert CanBatch._from_native(batch._to_native()) == batch
for kwargs, error in [
    ({"frames": [frame]*3}, ValueError), ({"frames": [42]}, TypeError),
    ({"tags": ["abcd"]}, ValueError), ({"chunks": [b"long"]}, ValueError),
    ({"faults": [65536]}, ValueError), ({"tags": "ab"}, TypeError),
    ({"faults": b"12"}, TypeError), ({"faults": bytearray(2)}, TypeError),
]:
    try: CanBatch(0, **kwargs)
    except error: pass
    else: raise AssertionError(kwargs)
"#,
        )
        .env("PYTHONPATH", directory.path().join("python"))
        .output()
        .unwrap();
    assert!(
        python.status.success(),
        "{}",
        String::from_utf8_lossy(&python.stderr)
    );
    let root = wirelink_root();
    let mut cc = Command::new("cc");
    cc.args([
        "-std=c11",
        "-Wall",
        "-Wextra",
        "-Wpedantic",
        "-Werror",
        "-c",
    ])
    .arg(directory.path().join("generated/device.c"))
    .arg("-I")
    .arg(root.join("include"))
    .arg("-o")
    .arg(directory.path().join("codec.o"));
    let mut cc_rt = Command::new("cc");
    cc_rt
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-Werror",
            "-c",
        ])
        .arg(root.join("src/codec.c"))
        .arg("-I")
        .arg(root.join("include"))
        .arg("-o")
        .arg(directory.path().join("codec_rt.o"));
    let mut core_commands = Vec::new();
    for source in ["node", "endpoint", "packet_port"] {
        let mut command = Command::new("cc");
        command
            .args([
                "-std=c11",
                "-Wall",
                "-Wextra",
                "-Wpedantic",
                "-Werror",
                "-c",
            ])
            .arg(root.join(format!("src/{source}.c")))
            .arg("-I")
            .arg(root.join("include"))
            .arg("-o")
            .arg(directory.path().join(format!("{source}.o")));
        core_commands.push(command);
    }
    let mut cxx = Command::new("c++");
    cxx.args(["-std=c++20", "-Wall", "-Wextra", "-Wpedantic", "-Werror"])
        .arg(directory.path().join("test.cpp"))
        .arg(directory.path().join("codec.o"))
        .arg(directory.path().join("codec_rt.o"))
        .arg(directory.path().join("node.o"))
        .arg(directory.path().join("endpoint.o"))
        .arg(directory.path().join("packet_port.o"));
    for include in [
        root.join("include"),
        directory.path().join("include"),
        directory.path().join("generated"),
        directory.path().join("src"),
    ] {
        cxx.arg("-I").arg(include);
    }
    let executable = directory.path().join("test");
    cxx.arg("-o").arg(&executable);
    if std::env::var_os("WLC_TEST_SANITIZE").is_some() {
        for command in [&mut cc, &mut cc_rt, &mut cxx]
            .into_iter()
            .chain(core_commands.iter_mut())
        {
            command.args([
                "-fsanitize=address,undefined",
                "-fno-omit-frame-pointer",
                "-g",
            ]);
        }
    }
    if std::env::var_os("WLC_TEST_X87").is_some() {
        cc.args(["-mfpmath=387", "-mno-sse"]);
        cc_rt.args(["-mfpmath=387", "-mno-sse"]);
        cxx.args(["-mfpmath=387"]);
    }
    // Compile the actual sync/async facade and C-only callback bridge too. This
    // fixture includes names such as Mode and catches C/C++ namespace mistakes.
    let mut bridge = Command::new("cc");
    bridge
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-Werror",
            "-c",
        ])
        .arg(directory.path().join("src/endpoint.c"))
        .arg("-o")
        .arg(directory.path().join("sdk_endpoint.o"));
    let mut client = Command::new("c++");
    client
        .args([
            "-std=c++20",
            "-Wall",
            "-Wextra",
            "-Wpedantic",
            "-Werror",
            "-c",
        ])
        .arg(directory.path().join("src/client.cpp"))
        .arg("-o")
        .arg(directory.path().join("client.o"));
    for command in [&mut bridge, &mut client] {
        for include in [
            root.join("include"),
            root.join("bindings/cpp/include"),
            root.join("runtime/host/include"),
            directory.path().join("include"),
            directory.path().join("generated"),
        ] {
            command.arg("-I").arg(include);
        }
    }
    let bridge_executable = directory.path().join("bridge_test");
    let mut bridge_link = Command::new("cc");
    bridge_link
        .args(["-std=c11", "-Wall", "-Wextra", "-Wpedantic", "-Werror"])
        .arg(directory.path().join("bridge_test.c"));
    for object in [
        "codec",
        "codec_rt",
        "node",
        "endpoint",
        "packet_port",
        "sdk_endpoint",
    ] {
        bridge_link.arg(directory.path().join(format!("{object}.o")));
    }
    for include in [
        root.join("include"),
        root.join("runtime/host/include"),
        directory.path().join("generated"),
        directory.path().join("src"),
    ] {
        bridge_link.arg("-I").arg(include);
    }
    bridge_link.arg("-o").arg(&bridge_executable);
    if std::env::var_os("WLC_TEST_SANITIZE").is_some() {
        bridge.args([
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
            "-g",
        ]);
        bridge_link.args([
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
            "-g",
        ]);
    }
    for command in &mut core_commands {
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{command:?}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    for command in [
        &mut cc,
        &mut cc_rt,
        &mut cxx,
        &mut bridge,
        &mut client,
        &mut bridge_link,
        &mut Command::new(&executable),
        &mut Command::new(&bridge_executable),
    ] {
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{command:?}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn cli_is_idempotent_and_requires_explicit_overwrite() {
    let directory = tempdir().unwrap();
    let schema = directory.path().join("device.wl");
    let output = directory.path().join("sdk");
    fs::write(&schema, SCHEMA).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wlc"))
            .arg("sdk")
            .arg(&schema)
            .arg("--out-dir")
            .arg(&output)
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(run(&[]).status.success());
    assert!(run(&[]).status.success());
    let client = output.join("src/client.cpp");
    fs::write(&client, "user edit").unwrap();
    assert!(!run(&[]).status.success());
    assert_eq!(fs::read_to_string(&client).unwrap(), "user edit");
    assert!(run(&["--overwrite"]).status.success());
    assert!(!run(&["--overwrite", "--name", "other"]).status.success());
    fs::write(&schema, SCHEMA.replace("string<12>", "string")).unwrap();
    let previous = fs::read(&client).unwrap();
    assert!(!run(&["--overwrite"]).status.success());
    assert_eq!(previous, fs::read(&client).unwrap());
}

#[test]
fn cli_resolves_imported_rpc_declarations_and_local_host_node() {
    let directory = tempdir().unwrap();
    fs::write(
        directory.path().join("product.wl"),
        r#"import "device.wl"; node host { lease_ms=50; on_session_close=host_closed; on_session_open=host_opened; call GetInfo; call Configure; call EchoCall; }"#,
    )
    .unwrap();
    fs::write(
        directory.path().join("device.wl"),
        SCHEMA.split("node host").next().unwrap(),
    )
    .unwrap();
    let output = directory.path().join("sdk");
    let result = Command::new(env!("CARGO_BIN_EXE_wlc"))
        .arg("sdk")
        .arg(directory.path().join("product.wl"))
        .args(["--name", "composed", "--package-version", "2.3.4.dev5"])
        .arg("--out-dir")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        fs::read_to_string(output.join("generated/composed.h"))
            .unwrap()
            .contains("composed_call_get_info_ex")
    );
    let c = fs::read_to_string(output.join("generated/composed.c")).unwrap();
    assert!(c.contains(".role = WL_SESSION_CLIENT, .lease_ms = 50U"));
    assert!(c.contains(".on_open = NULL, .on_close = NULL"));
    assert!(!c.contains("host_closed") && !c.contains("host_opened"));
    assert!(
        fs::read_to_string(output.join("pyproject.toml"))
            .unwrap()
            .contains("version = \"2.3.4.dev5\"")
    );
    assert!(
        fs::read_to_string(output.join("CMakeLists.txt"))
            .unwrap()
            .contains("VERSION 2.3.4")
    );
}

#[test]
fn udp_bridge_uses_separate_direction_limits_and_a_receive_sentinel() {
    let generated = sdk(
        "message Request @id(1) { packed fixed32 values[16] @id(1); } message Response @id(2) {}",
        RPC,
    )
    .unwrap();
    let header = &generated.files["generated/device.h"];
    assert!(header.contains("#define DEVICE_RX_WIRE_MAX 16U"));
    assert!(header.contains("#define DEVICE_TX_WIRE_MAX 78U"));
    assert!(header.contains("#define DEVICE_RX_UNIT_SIZE 17U"));
    assert!(header.contains("rx[2U][DEVICE_RX_UNIT_SIZE]"));
    let source = &generated.files["generated/device.c"];
    assert!(
        source.contains(".rx_wire_max = DEVICE_RX_WIRE_MAX, .tx_wire_max = DEVICE_TX_WIRE_MAX")
    );
}

#[test]
fn sdk_bridge_owns_completion_even_with_schema_static_done_symbol() {
    let generated = sdk(
        SIMPLE,
        "node host { call Call(Request) -> Response = application_done; }",
    )
    .unwrap();
    assert!(!generated.files["generated/device.c"].contains("application_done"));
    assert!(generated.files["src/endpoint.c"].contains("device_call_call_ex"));
    assert!(generated.files["src/endpoint.c"].contains("state->request, now, timeout"));
}

#[test]
fn cli_requires_selection_for_multiple_clients_and_synthesizes_only_without_clients() {
    let directory = tempdir().unwrap();
    let schema = directory.path().join("device.wl");
    let output = directory.path().join("sdk");
    fs::write(&schema, format!("{SIMPLE} rpc Call(Request) -> Response; node one {{ call Call; }} node two {{ call Call; }}")).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wlc"))
            .arg("sdk")
            .arg(&schema)
            .arg("--out-dir")
            .arg(&output)
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(!run(&[]).status.success());
    let selected = run(&["--node", "one"]);
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    let explicit = fs::read(output.join("generated/device.h")).unwrap();
    fs::write(&schema, format!("{SIMPLE} rpc Call(Request) -> Response;")).unwrap();
    let synthesized = run(&["--overwrite"]);
    assert!(
        synthesized.status.success(),
        "{}",
        String::from_utf8_lossy(&synthesized.stderr)
    );
    assert_eq!(
        explicit,
        fs::read(output.join("generated/device.h")).unwrap()
    );
}

/// Exercises installed optional components, native extension loading, and real I/O.
/// See docs/sdk.md for the Linux development dependencies.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "requires an installed Wirelink host with serial/USB, backend sources, and nanobind"]
fn compiled_transport_sdks() {
    let prefix = std::env::var("WLC_TEST_WIRELINK_PREFIX").expect("set WLC_TEST_WIRELINK_PREFIX");
    let backend = std::env::var_os("WIRELINK_ASTRIAL_SOURCE_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| wirelink_root().with_file_name("astrial"));
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sdk/streams");
    let run = |command: &mut Command| {
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{command:?}\n{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let components = tempdir().unwrap();
    run(Command::new("cmake")
        .arg("-S")
        .arg(&fixtures)
        .arg("-B")
        .arg(components.path())
        .arg(format!("-DWLC_TEST_WIRELINK_PREFIX={prefix}")));
    let usb_ctrl = components
        .path()
        .join("usb_ctrl")
        .exists()
        .then_some("usb_ctrl");
    for transport in ["udp", "serial", "usb_bulk"].into_iter().chain(usb_ctrl) {
        let temp = tempdir().unwrap();
        let dir = temp.path();
        let schema = dir.join("stream.wl");
        let lease = if transport == "udp" {
            "lease_ms = 2000; session_role = client;"
        } else {
            ""
        };
        fs::write(&schema, format!("message Batch @id(1) {{ repeated uint16 values<3> @id(1); }}
            message Request @id(2) {{ uint32 number @id(1); }}
            message Reply @id(3) {{ uint32 number @id(1); }}
            node host {{ {lease} call Echo(Request) -> Reply; send Batch; recv Batch = app_recv; }}")).unwrap();
        let sdk = dir.join("sdk");
        let build = dir.join("build");
        run(Command::new(env!("CARGO_BIN_EXE_wlc"))
            .arg("sdk")
            .arg(schema)
            .args(["--transport", transport, "--out-dir"])
            .arg(&sdk));
        if transport != "usb_ctrl" {
            let tests = sdk.join("tests");
            fs::create_dir(&tests).unwrap();
            fs::copy(fixtures.join("client.cpp"), tests.join("client.cpp")).unwrap();
            fs::write(tests.join("CMakeLists.txt"), format!("add_executable(stream_client_test client.cpp)\ntarget_link_libraries(stream_client_test PRIVATE StreamSdk::client)\ntarget_compile_definitions(stream_client_test PRIVATE TEST_{transport})\ntarget_compile_options(stream_client_test PRIVATE -UNDEBUG -Wall -Wextra -Wpedantic -Werror)\n")).unwrap();
        }
        let mut config = Command::new("cmake");
        config
            .arg("-S")
            .arg(&sdk)
            .arg("-B")
            .arg(&build)
            .args([
                "-DCMAKE_BUILD_TYPE=Release",
                "-DSTREAM_BUILD_PYTHON=ON",
                "-DCMAKE_COMPILE_WARNING_AS_ERROR=ON",
            ])
            .arg(format!("-DCMAKE_PREFIX_PATH={prefix}"))
            .arg(format!(
                "-DCMAKE_LIBRARY_OUTPUT_DIRECTORY={}",
                sdk.join("python/stream_sdk").display()
            ));
        if matches!(transport, "serial" | "usb_bulk") {
            config
                .arg(format!(
                    "-DCMAKE_PROJECT_StreamSdk_INCLUDE={}",
                    fixtures.join("backend.cmake").display()
                ))
                .arg(format!(
                    "-DWIRELINK_ASTRIAL_SOURCE_DIR={}",
                    backend.display()
                ))
                .arg(format!(
                    "-DTEST_USB={}",
                    if transport == "usb_bulk" { "ON" } else { "OFF" }
                ));
        }
        run(&mut config);
        run(Command::new("cmake")
            .arg("--build")
            .arg(&build)
            .args(["--parallel", "4"]));
        let mut python = Command::new("python3");
        python.env("PYTHONPATH", sdk.join("python"));
        if transport == "usb_ctrl" {
            python.args(["-c", "from stream_sdk import Client, UsbCtrl"]);
        } else {
            python
                .arg(fixtures.join("peer.py"))
                .arg(transport)
                .arg(build.join("tests/stream_client_test"));
        }
        run(&mut python);
    }
}
