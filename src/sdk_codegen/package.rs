// SPDX-License-Identifier: Apache-2.0
use super::plan::Plan;
use std::collections::BTreeMap;

pub(super) fn emit(plan: &Plan<'_>, files: &mut BTreeMap<String, String>) {
    let name = &plan.options.name;
    let distribution = format!("wirelink-{}", plan.package.replace('_', "-"));
    let upper = name.to_uppercase();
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
        super::SdkTransport::UsbCtrl => (
            "cpp_usb_ctrl",
            "Wirelink::cpp_usb_ctrl",
            " usb_ctrl cpp_usb_ctrl",
            "UsbCtrl()",
            " Enable WIRELINK_BUILD_USB_CTRL_ADAPTER and install libusb-1.0. The target needs the libusb runtime. Use a serial number to select one device when multiple interfaces match.",
        ),
        super::SdkTransport::UsbBulk => (
            "cpp_host cpp_usb",
            "Wirelink::cpp_usb",
            " usb cpp_usb",
            "UsbBulk()",
            " Enable the Wirelink USB bulk adapter. Provide its matching position-independent backend target before finding the package (`WirelinkBackend::usb`). Distribute the USB system runtime as required for the target platform.",
        ),
    };
    #[derive(serde::Serialize)]
    struct Package<'a> {
        wirelink_version: String,
        send: Option<String>,
        recv: Option<String>,
        transport: &'a str,
        class: &'a str,
        components: &'a str,
        libraries: &'a str,
        static_deps: &'a str,
        example: &'a str,
        build_note: &'a str,
        name: &'a str,
        py_package: &'a str,
        cmake_package: &'a str,
        cmake_version: &'a str,
        version: &'a str,
        upper: String,
        distribution: &'a str,
    }
    let context = Package {
        wirelink_version: format!("{}.{}.0", crate::WIRELINK_MAJOR, crate::WIRELINK_MIN_MINOR),
        send: plan
            .node
            .send_routes
            .first()
            .map(|r| super::plan::identifier(&r.message_name)),
        recv: plan
            .node
            .recv_routes
            .first()
            .map(|r| super::plan::identifier(&r.message_name)),
        transport: transport.name(),
        class: transport.class(),
        components,
        libraries,
        static_deps,
        example,
        build_note,
        name,
        py_package: &plan.package,
        cmake_package: &plan.cmake_package,
        cmake_version: &plan.cmake_version,
        version: &plan.options.package_version,
        upper,
        distribution: &distribution,
    };
    for (path, template) in [
        ("CMakeLists.txt".into(), "CMakeLists.txt.in"),
        (
            format!("cmake/{}Config.cmake.in", plan.cmake_package),
            "Config.cmake.in",
        ),
        ("pyproject.toml".into(), "pyproject.toml.in"),
        ("README.md".into(), "README.md.in"),
    ] {
        files.insert(path, crate::template::render(template, &context));
    }
    #[derive(serde::Serialize)]
    struct SdkInfo<'a> {
        format: &'static str,
        transport: &'static str,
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
            namespace: name,
            python_package: &plan.package,
            distribution: &distribution,
            version: &plan.options.package_version,
        }),
    );
    if transport == super::SdkTransport::UsbCtrl {
        files.insert(
            "licenses/libusb.txt".into(),
            include_str!("templates/licenses/libusb.txt").into(),
        );
    }
    if matches!(
        transport,
        super::SdkTransport::Serial | super::SdkTransport::UsbBulk
    ) {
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
