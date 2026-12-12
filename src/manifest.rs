// SPDX-License-Identifier: ISC
//! Deterministic provenance manifests for generated artifacts.

use crate::{
    codec_plan::{CodecPlan, CodecProfile},
    codegen::upper_snake,
    node::{Capacity, Framing, Handlers, MsgPolicy, Node, SessionRole, TxPriority},
};
use serde::Serialize;
use std::collections::BTreeMap;

use crate::{
    identity::schema_identity,
    semantic::{ResolvedType, SemanticModel, Symbol},
};

/// Wirelink major required by generated C.
pub const WIRELINK_MAJOR: u16 = 1;
/// Raise only when generated code needs an API introduced in a later minor.
pub const WIRELINK_MIN_MINOR: u16 = 0;
/// Stable JSON manifest format identifier.
pub const CODEGEN_MANIFEST_FORMAT: &str = "wirelink-codegen-manifest-v2";
/// Diagnostic, non-cryptographic artifact digest algorithm.
pub const ARTIFACT_DIGEST_ALGORITHM: &str = "fnv1a64-domain-bytes-v1";
/// Compiler name embedded in generated provenance.
pub const COMPILER_NAME: &str = "wlc";
/// Cargo package version embedded in generated provenance.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

const FNV1A_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;
const ARTIFACT_DIGEST_DOMAIN: &[u8] = b"wlc.generated-artifact.v1";

/// One generated artifact included in a provenance manifest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ManifestArtifact<'a> {
    pub path: &'a str,
    pub contents: &'a [u8],
}

#[derive(Serialize)]
struct Compiler {
    name: &'static str,
    version: &'static str,
}
#[derive(Serialize)]
struct Identity {
    algorithm: &'static str,
    schema: String,
    node: Option<String>,
}
#[derive(Serialize)]
struct Artifact<'a> {
    path: &'a str,
    size: usize,
    digest: String,
}
#[derive(Serialize)]
struct BoundedField<'a> {
    message: &'a str,
    message_id: u16,
    field: &'a str,
    field_number: u16,
    kind: &'static str,
    max_length: u16,
}
#[derive(Serialize)]
struct CodegenManifest<'a> {
    format: &'static str,
    compiler: Compiler,
    wirelink_major: u16,
    wirelink_min_minor: u16,
    module: &'a str,
    identity: Identity,
    codec_formats: BTreeMap<String, String>,
    bounded_fields: Vec<BoundedField<'a>>,
    artifact_digest_algorithm: &'static str,
    artifacts: Vec<Artifact<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nodes: Option<&'a [NodeManifestEntry<'a>]>,
}

#[derive(Serialize)]
pub(crate) struct NodeManifestEntry<'a> {
    name: &'a str,
    framing: Framing,
    handlers: Handlers,
    timeout_ms: u32,
    rx_slots: u8,
    rx_unit_size: u16,
    request_frame_capacity: u64,
    reply_frame_capacity: u64,
    message_frame_capacity: u64,
    rx_frame_capacity: u64,
    tx_frame_capacity: u64,
    rx_wire_capacity: u64,
    tx_wire_capacity: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    rx_unit_align: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_role: Option<SessionRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_msg_slots: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_reply_slots: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    msg_policy: Option<MsgPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_priority: Option<TxPriority>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_payload: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_route_id: Option<u16>,
}

impl<'a> NodeManifestEntry<'a> {
    pub(crate) fn new(n: &'a Node, c: Capacity) -> Self {
        Self {
            name: &n.name,
            framing: n.framing,
            handlers: n.handlers,
            timeout_ms: n.timeout_ms,
            rx_slots: n.rx_slots,
            rx_unit_size: c.rx_unit_size,
            request_frame_capacity: c.request,
            reply_frame_capacity: c.reply,
            message_frame_capacity: c.message,
            rx_frame_capacity: c.rx,
            tx_frame_capacity: c.tx,
            rx_wire_capacity: c.rx_wire,
            tx_wire_capacity: c.tx_wire,
            rx_unit_align: (n.rx_unit_align > 1).then_some(n.rx_unit_align),
            lease_ms: (n.lease_ms > 0).then_some(n.lease_ms),
            session_role: n.session_role,
            tx_reply_slots: (n.tx_reply_slots != 3).then_some(n.tx_reply_slots),
            tx_msg_slots: (n.tx_msg_slots != 1).then_some(n.tx_msg_slots),
            msg_policy: (n.msg_policy != MsgPolicy::Block).then_some(n.msg_policy),
            tx_priority: (n.tx_priority != TxPriority::Fifo).then_some(n.tx_priority),
            max_payload: (n.max_payload != 2048).then_some(n.max_payload),
            max_route_id: (n.max_route_id != u16::MAX).then_some(n.max_route_id),
        }
    }
}

pub(crate) fn pretty_json(value: &impl Serialize) -> String {
    let mut json = serde_json::to_string_pretty(value).expect("serializable manifest");
    json.push('\n');
    json
}

/// Emit provenance for a standalone schema using the default codec.
pub fn generate_codegen_manifest(
    module: &str,
    schema: &SemanticModel,
    node_identity: Option<u64>,
    artifacts: &[ManifestArtifact<'_>],
) -> String {
    match CodecPlan::new(schema, CodecProfile::SchemaV1) {
        Ok(plan) => codegen_manifest(module, schema, node_identity, artifacts, &plan, None),
        // Standalone provenance describes caller-supplied bytes. Even if an encoded
        // size exceeds u64, its default codec is still known for every message.
        Err(_) => {
            let formats = schema
                .declarations
                .iter()
                .filter_map(|symbol| match symbol {
                    Symbol::Message(m) => Some(codec_format(&m.name, CodecProfile::SchemaV1)),
                    Symbol::Enum(_) => None,
                })
                .collect();
            serialize_manifest(module, schema, node_identity, artifacts, formats, None)
        }
    }
}

fn codec_format(name: &str, profile: CodecProfile) -> (String, String) {
    (
        format!("{}_CODEC_FORMAT", upper_snake(name)),
        profile.name().to_owned(),
    )
}

pub(crate) fn codegen_manifest(
    module: &str,
    schema: &SemanticModel,
    node_identity: Option<u64>,
    artifacts: &[ManifestArtifact<'_>],
    codecs: &CodecPlan<'_>,
    nodes: Option<&[NodeManifestEntry<'_>]>,
) -> String {
    let formats = codecs
        .messages
        .values()
        .map(|m| codec_format(&m.message.name, m.profile))
        .collect();
    serialize_manifest(module, schema, node_identity, artifacts, formats, nodes)
}

fn serialize_manifest(
    module: &str,
    schema: &SemanticModel,
    node_identity: Option<u64>,
    artifacts: &[ManifestArtifact<'_>],
    codec_formats: BTreeMap<String, String>,
    nodes: Option<&[NodeManifestEntry<'_>]>,
) -> String {
    let mut artifacts = artifacts.to_vec();
    artifacts.sort_by_key(|a| (a.path, a.contents));
    let artifacts = artifacts
        .iter()
        .map(|a| Artifact {
            path: a.path,
            size: a.contents.len(),
            digest: format!("0x{:016x}", artifact_digest(a.contents)),
        })
        .collect();
    let mut bounded_fields = Vec::new();
    for symbol in &schema.declarations {
        if let Symbol::Message(m) = symbol {
            for f in &m.fields {
                if let Some(max_length) = f.max_length {
                    let kind = match f.ty {
                        ResolvedType::Bytes => "bytes",
                        ResolvedType::String => "string",
                        _ => unreachable!("only string and bytes fields may carry a bound"),
                    };
                    bounded_fields.push(BoundedField {
                        message: &m.name,
                        message_id: m.id,
                        field: &f.name,
                        field_number: f.number,
                        kind,
                        max_length,
                    });
                }
            }
        }
    }
    pretty_json(&CodegenManifest {
        format: CODEGEN_MANIFEST_FORMAT,
        compiler: Compiler {
            name: COMPILER_NAME,
            version: COMPILER_VERSION,
        },
        wirelink_major: WIRELINK_MAJOR,
        wirelink_min_minor: WIRELINK_MIN_MINOR,
        module,
        identity: Identity {
            algorithm: crate::IDENTITY_ALGORITHM,
            schema: format!("0x{:016x}", schema_identity(schema)),
            node: node_identity.map(|id| format!("0x{id:016x}")),
        },
        codec_formats,
        bounded_fields,
        artifact_digest_algorithm: ARTIFACT_DIGEST_ALGORITHM,
        artifacts,
        nodes,
    })
}

fn artifact_digest(contents: &[u8]) -> u64 {
    let mut hash = FNV1A_OFFSET;
    for byte in ARTIFACT_DIGEST_DOMAIN
        .iter()
        .copied()
        .chain([0xff])
        .chain(contents.iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}
