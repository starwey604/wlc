// SPDX-License-Identifier: Apache-2.0
//! Generate an owned C++20 / typed Python synchronous/asynchronous SDK project.
use std::collections::BTreeMap;

use miette::Diagnostic;
use thiserror::Error;

use crate::{
    ManifestArtifact, SemanticModel,
    codec_plan::CodecPlan,
    node::{Framing, Handlers, Node},
    node_identity,
};

mod cpp;
mod package;
mod plan;
mod python;
mod view;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum SdkTransport {
    #[default]
    Udp,
    Serial,
    UsbBulk,
    UsbCtrl,
}

impl SdkTransport {
    fn name(self) -> &'static str {
        match self {
            Self::Udp => "udp",
            Self::Serial => "serial",
            Self::UsbBulk => "usb_bulk",
            Self::UsbCtrl => "usb_ctrl",
        }
    }
    fn class(self) -> &'static str {
        match self {
            Self::Udp => "Udp",
            Self::Serial => "Serial",
            Self::UsbBulk => "UsbBulk",
            Self::UsbCtrl => "UsbCtrl",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SdkOptions {
    /// Portable lower_snake_case C++ namespace; Python package is <name>_sdk.
    pub name: String,
    /// MAJOR.MINOR.PATCH, optionally followed by .devN.
    pub package_version: String,
    pub transport: SdkTransport,
}

impl Default for SdkOptions {
    fn default() -> Self {
        Self {
            name: "client".into(),
            package_version: "0.1.0.dev1".into(),
            transport: SdkTransport::Udp,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneratedSdk {
    /// Sorted project-relative paths. No host paths or timestamps are embedded.
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Diagnostic, Error, Eq, PartialEq)]
#[error("SDK generation failed: {0}")]
#[diagnostic(code(wlc::sdk_codegen))]
pub struct SdkCodegenError(pub String);

/// Validate the whole project before emitting anything. Reuses the C wire implementation.
pub fn generate_sdk(
    schema: &SemanticModel,
    node: &Node,
    options: &SdkOptions,
) -> Result<GeneratedSdk, SdkCodegenError> {
    let plan = plan::Plan::new(schema, node, options)?;
    let name = &options.name;
    let mut client = node.clone();
    client.name = name.clone();
    match options.transport {
        SdkTransport::Serial if matches!(node.framing, Framing::Native | Framing::CobsCrc16) => {
            client.framing = Framing::CobsCrc16;
        }
        SdkTransport::Udp if node.framing == Framing::Native => {}
        SdkTransport::UsbCtrl if node.framing == Framing::Native => {
            client.max_payload = client.max_payload.min(508);
        }
        SdkTransport::UsbBulk if node.framing == Framing::Native => {
            client.rx_unit_align = client.rx_unit_align.max(512);
        }
        transport => {
            return Err(SdkCodegenError(format!(
                "{} SDK does not support framing = {}",
                transport.name(),
                node.framing.name()
            )));
        }
    }
    for route in &mut client.recv_routes {
        route.handler = None;
    }
    client.handlers = Handlers::Static;
    // Session installs its lifecycle callbacks on the bound host node.
    client.on_session_open = None;
    client.on_session_close = None;
    // The host bridge supplies a per-call completion through the explicit API.
    for call in &mut client.calls {
        call.handler = None;
    }
    let nodes = std::slice::from_ref(&client);
    let generation = crate::node_codegen::NodeGeneration::new(schema, nodes, name)
        .map_err(|e| SdkCodegenError(e.to_string()))?;
    let artifacts = generation.emit(false).files;
    let mut files = artifacts
        .into_iter()
        .map(|(p, c)| (format!("generated/{p}"), c))
        .collect::<BTreeMap<_, _>>();
    let view = view::SdkView::new(&plan);
    cpp::emit(&plan, &view, &mut files);
    python::emit(&plan, &view, &mut files);
    package::emit(&plan, &mut files);
    files.insert("wlc-sdk-name.txt".into(), format!("{name}\n"));
    let manifest = manifest(schema, &client, name, &files, &generation.codecs);
    files.insert("wlc-sdk-manifest.json".into(), manifest);
    Ok(GeneratedSdk { files })
}

fn manifest(
    schema: &SemanticModel,
    node: &Node,
    name: &str,
    files: &BTreeMap<String, String>,
    codecs: &CodecPlan<'_>,
) -> String {
    let artifacts = files
        .iter()
        .map(|(path, contents)| ManifestArtifact {
            path,
            contents: contents.as_bytes(),
        })
        .collect::<Vec<_>>();
    crate::manifest::codegen_manifest(
        name,
        schema,
        Some(node_identity(node)),
        &artifacts,
        codecs,
        None,
    )
}
