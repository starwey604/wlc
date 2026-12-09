// SPDX-License-Identifier: Apache-2.0
//! Reviewable node resource plan, separate from artifact provenance.
use crate::{
    SemanticModel,
    ast::Cardinality,
    codec_plan::{CodecPlan, CodecProfile, ValueEncoding},
    manifest::{NodeManifestEntry, pretty_json},
    node::{Node, NodeError},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
pub const NODE_PLAN_FORMAT: &str = "wirelink-node-plan-v1";
#[derive(Serialize)]
struct NodePlan<'a> {
    format: &'static str,
    nodes: Vec<NodeManifestEntry<'a>>,
    codecs: Vec<MessagePlan>,
}
#[derive(Serialize)]
struct MessagePlan {
    message_id: u16,
    codec: &'static str,
    max_encoded_size: Option<u64>,
    presence_bytes: usize,
    fields: Vec<FieldPlan>,
}
#[derive(Serialize)]
struct FieldPlan {
    id: u16,
    cardinality: &'static str,
    encoding: String,
    presence_bit: Option<usize>,
    wire_type: Option<u8>,
    max_length: Option<u16>,
    packed_count: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_count: Option<u16>,
}

pub fn generate_node_plan_manifest(
    schema: &SemanticModel,
    nodes: &[Node],
) -> Result<String, NodeError> {
    let generation = crate::node_codegen::NodeGeneration::new(schema, nodes, "plan")?;
    let mut groups = BTreeMap::<CodecProfile, BTreeSet<u16>>::new();
    for node in nodes {
        for r in node.send_routes.iter().chain(&node.recv_routes) {
            groups.entry(r.codec).or_default().insert(r.message_id);
        }
        for r in node.calls.iter().chain(&node.serves) {
            groups
                .entry(CodecProfile::SchemaV1)
                .or_default()
                .extend([r.request_id, r.response_id]);
        }
    }
    if nodes.is_empty() {
        groups.insert(
            CodecProfile::SchemaV1,
            schema
                .declarations
                .iter()
                .filter_map(|s| match s {
                    crate::semantic::Symbol::Message(m) => Some(m.id),
                    _ => None,
                })
                .collect(),
        );
    }
    let mut codecs = Vec::new();
    for (codec, ids) in groups {
        let plan = CodecPlan::selected(schema, codec, ids)
            .map_err(|e| crate::node::error(e.to_string()))?;
        for (message_id, message) in plan.messages {
            let fields = message
                .fields
                .iter()
                .map(|f| FieldPlan {
                    id: f.field.number,
                    cardinality: cardinality(f.field.cardinality),
                    encoding: encoding(f.encoding),
                    presence_bit: f.presence_bit,
                    wire_type: f.wire_type,
                    max_length: f.field.max_length,
                    packed_count: match f.field.cardinality {
                        Cardinality::Packed(n) | Cardinality::RequiredPacked(n) => Some(n),
                        _ => None,
                    },
                    max_count: match f.field.cardinality {
                        Cardinality::BoundedRepeated(n) => Some(n),
                        _ => None,
                    },
                })
                .collect();
            codecs.push(MessagePlan {
                message_id,
                codec: codec.name(),
                max_encoded_size: message.max_encoded_size,
                presence_bytes: message.presence_bytes,
                fields,
            });
        }
    }
    Ok(pretty_json(&NodePlan {
        format: NODE_PLAN_FORMAT,
        nodes: generation.entries(),
        codecs,
    }))
}
fn encoding(value: ValueEncoding) -> String {
    match value {
        ValueEncoding::Bool => "bool".into(),
        ValueEncoding::UnsignedVarint(bits) => format!("uvar{bits}"),
        ValueEncoding::ZigzagVarint(bits) => format!("zigzag{bits}"),
        ValueEncoding::EnumZigzag => "enum-zigzag32".into(),
        ValueEncoding::LittleEndian(bytes) => format!("le{}", bytes * 8),
        ValueEncoding::IeeeLittleEndian(bytes) => format!("ieee-le{}", bytes * 8),
        ValueEncoding::Bytes => "bytes".into(),
        ValueEncoding::Utf8 => "utf8".into(),
        ValueEncoding::Message(id) => format!("message-{id}"),
    }
}

fn cardinality(value: Cardinality) -> &'static str {
    match value {
        Cardinality::Optional => "optional",
        Cardinality::Required => "required",
        Cardinality::BoundedRepeated(_) => "bounded_repeated",
        Cardinality::Repeated => "repeated",
        Cardinality::Packed(_) => "packed",
        Cardinality::RequiredPacked(_) => "required_packed",
    }
}
