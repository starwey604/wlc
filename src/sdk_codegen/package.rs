// SPDX-License-Identifier: Apache-2.0
use super::{BINDING_API_VERSION, plan::Plan};
use std::collections::BTreeMap;

pub(super) fn emit(plan: &Plan<'_>, files: &mut BTreeMap<String, String>) {
    let name = &plan.options.name;
    let distribution = format!("wirelink-{}", plan.package.replace('_', "-"));
    let upper = name.to_uppercase();
    let api = BINDING_API_VERSION.to_string();
    let transport = plan.options.transport;
    let (components, libraries, static_deps, example, build_note) = match transport {
        super::SdkTransport::Udp => (
            "cpp_host",
            "Wirelink::cpp_host",
            "",
            r#"Udp(peer=("127.0.0.1", 49101))"#,
            "",
        ),
        super::SdkTransport::Serial => (
            "cpp_host cpp_serial",
            "Wirelink::cpp_serial Wirelink::stream_cobs_crc16",
            " serial cpp_serial stream_cobs_crc16",
            r#"Serial(port="/dev/ttyUSB0")"#,
            " Enable the Wirelink serial adapter. Provide its matching position-independent backend target before finding the package (`WirelinkBackend::serial`).",
        ),
        super::SdkTransport::UsbBulk => (
            "cpp_host cpp_usb",
            "Wirelink::cpp_usb",
            " usb cpp_usb",
            "UsbBulk()",
            " Enable the Wirelink USB bulk adapter. Provide its matching position-independent backend target before finding the package (`WirelinkBackend::usb`). Distribute the USB system runtime as required for the target platform.",
        ),
    };
    let mut stream_guide = String::new();
    if let Some(r) = plan.node.send_routes.first() {
        let m = super::plan::identifier(&r.message_name);
        stream_guide.push_str(&format!("Send an ordinary message with `send_{m}`; Python also accepts an owned dataclass via `send_{m}_message`.\n\n"));
    }
    if let Some(r) = plan.node.recv_routes.first() {
        let m = super::plan::identifier(&r.message_name);
        stream_guide.push_str(&format!("Use `recv_{m}` to wait or `try_recv_{m}` to poll. Each receive route has its own 64-item FIFO. On overflow the oldest item is replaced. `recv_{m}_dropped()` counts lost items, including allocation failures. Buffered items remain readable after close. Once drained, a Python receive raises `ClosedError`; a receive deadline raises `RpcTimeoutError`.\n\nUse `async for item in client.iter_{m}()` to read until close, or `await client.recv_{m}(timeout=None)` to wait without a deadline.\n\n"));
    }
    if !stream_guide.is_empty() {
        stream_guide.insert_str(0, "## Ordinary messages\n\n");
    }
    #[derive(serde::Serialize)]
    struct BuildInfo<'a> {
        format: &'static str,
        namespace: &'a str,
        endpoint_contract: u16,
    }
    let build_info = crate::manifest::pretty_json(&BuildInfo {
        format: "wirelink-sdk-build-v3",
        namespace: name,
        endpoint_contract: 1,
    });
    let values = [
        ("BUILD_INFO", build_info.as_str()),
        ("STREAM_GUIDE", stream_guide.as_str()),
        ("TRANSPORT", transport.name()),
        ("CLASS", transport.class()),
        ("COMPONENTS", components),
        ("LIBRARIES", libraries),
        ("STATIC_DEPS", static_deps),
        ("EXAMPLE", example),
        ("BUILD_NOTE", build_note),
        ("NAME", name.as_str()),
        ("PY_PACKAGE", plan.package.as_str()),
        ("CMAKE_PACKAGE", plan.cmake_package.as_str()),
        ("CMAKE_VERSION", plan.cmake_version.as_str()),
        ("VERSION", plan.options.package_version.as_str()),
        ("UPPER", upper.as_str()),
        ("DISTRIBUTION", distribution.as_str()),
        ("BINDING_API", api.as_str()),
    ];
    for (path, template) in [
        (
            "CMakeLists.txt".to_owned(),
            include_str!("templates/CMakeLists.txt.in"),
        ),
        (
            format!("cmake/{}Config.cmake.in", plan.cmake_package),
            include_str!("templates/Config.cmake.in"),
        ),
        (
            "pyproject.toml".to_owned(),
            include_str!("templates/pyproject.toml.in"),
        ),
        (
            "README.md".to_owned(),
            include_str!("templates/README.md.in"),
        ),
    ] {
        files.insert(path, crate::template::render(template, &values));
    }
    #[derive(serde::Serialize)]
    struct SdkInfo<'a> {
        format: &'static str,
        transport: &'static str,
        binding_api: u32,
        namespace: &'a str,
        python_package: &'a str,
        distribution: &'a str,
        version: &'a str,
    }
    files.insert(
        "wlc-sdk-info.json".into(),
        crate::manifest::pretty_json(&SdkInfo {
            format: "wirelink-sdk-v1",
            transport: transport.name(),
            binding_api: BINDING_API_VERSION,
            namespace: name,
            python_package: &plan.package,
            distribution: &distribution,
            version: &plan.options.package_version,
        }),
    );
    if transport != super::SdkTransport::Udp {
        files.insert(
            "licenses/serial-usb-backend.txt".into(),
            include_str!("templates/licenses/serial-usb-backend.txt").into(),
        );
    }
    if transport == super::SdkTransport::Serial {
        files.insert(
            "licenses/asio.txt".into(),
            include_str!("templates/licenses/asio.txt").into(),
        );
        files.insert(
            "licenses/readerwriterqueue.txt".into(),
            include_str!("templates/licenses/readerwriterqueue.txt").into(),
        );
    }
    for (path, contents) in [
        ("LICENSE", include_str!("templates/LICENSE")),
        (
            "licenses/wirelink.txt",
            include_str!("templates/licenses/wirelink.txt"),
        ),
        (
            "licenses/nanobind.txt",
            include_str!("templates/licenses/nanobind.txt"),
        ),
        (
            "licenses/robin_map.txt",
            include_str!("templates/licenses/robin_map.txt"),
        ),
    ] {
        files.insert(path.into(), contents.into());
    }
}
