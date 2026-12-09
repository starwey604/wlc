// SPDX-License-Identifier: Apache-2.0
//! Self-contained nodes over the allocation-free packet endpoint.
use crate::{
    ManifestArtifact, SemanticModel,
    ast::Cardinality,
    codec_plan::CodecPlan,
    codegen::{c_identifier, local, type_name, upper_snake},
    manifest::NodeManifestEntry,
    node::{Capacity, Framing, Handlers, Node, NodeError, SessionRole},
    semantic::{MessageSymbol, ResolvedType, Symbol},
};
use std::collections::{BTreeMap, BTreeSet};
mod view;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GeneratedNodeC {
    pub files: BTreeMap<String, String>,
}
fn has_tx(n: &Node) -> bool {
    !n.calls.is_empty() || !n.serves.is_empty() || !n.send_routes.is_empty() || n.lease_ms > 0
}
fn message(schema: &SemanticModel, id: u16) -> &MessageSymbol {
    schema
        .declarations
        .iter()
        .find_map(|s| match s {
            Symbol::Message(m) if m.id == id => Some(m),
            _ => None,
        })
        .expect("resolved message")
}
fn shortcut(m: &MessageSymbol) -> bool {
    (1..=4).contains(&m.fields.len())
        && m.fields.iter().all(|f| {
            f.cardinality == Cardinality::Required
                && !matches!(
                    f.ty,
                    ResolvedType::String | ResolvedType::Bytes | ResolvedType::Message { .. }
                )
        })
}
fn register(names: &mut BTreeSet<String>, name: String) -> Result<(), NodeError> {
    if !names.insert(name.clone()) {
        return Err(crate::node::error(format!(
            "generated C identifier collision `{name}`"
        )));
    }
    Ok(())
}
pub(crate) fn check_names(schema: &SemanticModel, nodes: &[Node]) -> Result<(), NodeError> {
    // C typedefs, functions and enum constants share the ordinary namespace.
    // Macro names are also included because they can replace any such token.
    let mut names = BTreeSet::new();
    for s in &schema.declarations {
        let name = type_name(s.name());
        register(&mut names, format!("{name}_t"))?;
        match s {
            Symbol::Enum(e) => {
                for v in &e.values {
                    register(&mut names, upper_snake(&v.name))?;
                }
            }
            Symbol::Message(m) => {
                for suffix in [
                    "clear",
                    "encoded_size",
                    "encode",
                    "decode",
                    "decode_local",
                    "pos_decode_local",
                    "measure_fields",
                    "desc",
                    "fields",
                    "dense",
                    "wlc_clear_v",
                    "wlc_measure_v",
                    "wlc_encode_v",
                    "wlc_decode_v",
                    "pos_desc",
                ] {
                    register(&mut names, format!("{name}_{suffix}"))?;
                }
                for suffix in [
                    "MESSAGE_ID",
                    "CODEC_PROFILE",
                    "CODEC_FORMAT",
                    "HAS_MAX_ENCODED_SIZE",
                    "MAX_ENCODED_SIZE",
                ] {
                    register(&mut names, format!("{}_{suffix}", upper_snake(&m.name)))?;
                }
                let mut members = BTreeSet::new();
                for f in &m.fields {
                    let id = c_identifier(&f.name);
                    register(&mut members, id.clone())?;
                    match f.cardinality {
                        Cardinality::Repeated | Cardinality::BoundedRepeated(_) => {
                            register(&mut members, format!("{id}_count"))?;
                            if f.cardinality == Cardinality::Repeated {
                                register(&mut members, format!("{id}_capacity"))?;
                            }
                        }
                        Cardinality::Optional | Cardinality::Packed(_) => {
                            register(&mut members, format!("has_{id}"))?;
                        }
                        _ => {}
                    }
                    if f.max_length.is_some()
                        && matches!(f.cardinality, Cardinality::Required | Cardinality::Optional)
                    {
                        register(&mut names, format!("{name}_set_{}", c_identifier(&f.name)))?;
                    }
                }
            }
        }
    }
    for n in nodes {
        let mut reply_members = BTreeSet::new();
        let mut handler_members = BTreeSet::new();
        for r in &n.serves {
            register(&mut reply_members, type_name(&r.name))?;
            if n.handlers == Handlers::Dynamic {
                register(&mut handler_members, format!("on_{}", type_name(&r.name)))?;
            }
        }
        if n.handlers == Handlers::Dynamic {
            for r in &n.recv_routes {
                register(
                    &mut handler_members,
                    format!("on_{}", type_name(&r.message_name)),
                )?;
            }
        }
        let p = &n.name;
        if n.lease_ms > 0 {
            for (suffix, symbol) in [("open", &n.on_session_open), ("close", &n.on_session_close)] {
                if n.handlers == Handlers::Dynamic {
                    register(&mut handler_members, format!("on_session_{suffix}"))?;
                } else if let Some(symbol) = symbol {
                    register(&mut names, symbol.clone())?;
                    register(&mut names, format!("{p}_session_{suffix}"))?;
                }
            }
        }
        for suffix in [
            "REQUEST_FRAME_MAX",
            "REPLY_FRAME_MAX",
            "MESSAGE_FRAME_MAX",
            "RX_FRAME_MAX",
            "TX_FRAME_MAX",
            "RX_WIRE_MAX",
            "TX_WIRE_MAX",
            "RX_UNIT_SIZE",
        ] {
            register(&mut names, format!("{}_{suffix}", upper_snake(p)))?;
        }
        for suffix in [
            "node_t",
            "bind",
            "bind_instance",
            "bind_sync",
            "bind_sync_instance",
            "bind_impl",
            "route",
        ] {
            register(&mut names, format!("{p}_{suffix}"))?;
        }
        if !rx_routes(n).is_empty() {
            register(&mut names, format!("{p}_rx_routes"))?;
        }
        if n.handlers == Handlers::Dynamic {
            register(&mut names, format!("{p}_handlers_t"))?;
        }
        if n.framing != Framing::Native {
            register(&mut names, format!("{p}_stream_ops"))?;
        }
        if has_tx(n) {
            for suffix in ["tx_write_fn", "sync_write"] {
                register(&mut names, format!("{p}_{suffix}"))?;
            }
        }
        for r in &n.send_routes {
            let m = type_name(&r.message_name);
            register(&mut names, format!("{p}_send_{m}"))?;
            if shortcut(message(schema, r.message_id)) {
                register(&mut names, format!("{p}_send_{m}_val"))?;
            }
        }
        for r in &n.recv_routes {
            if n.handlers == Handlers::Static {
                register(
                    &mut names,
                    r.handler
                        .clone()
                        .unwrap_or_else(|| format!("{p}_on_{}", type_name(&r.message_name))),
                )?;
            }
        }
        for r in &n.serves {
            if n.handlers == Handlers::Static {
                register(
                    &mut names,
                    r.handler
                        .clone()
                        .unwrap_or_else(|| format!("{p}_on_{}", type_name(&r.name))),
                )?;
            }
        }
        for r in &n.calls {
            let rpc = type_name(&r.name);
            for suffix in [
                format!("{rpc}_cb_t"),
                format!("{rpc}_ex_cb_t"),
                format!("call_{rpc}"),
                format!("call_{rpc}_ex"),
                format!("call_{rpc}_start"),
                format!("complete_{rpc}"),
                format!("complete_{rpc}_ex"),
            ] {
                register(&mut names, format!("{p}_{suffix}"))?;
            }
            if let Some(h) = &r.handler {
                register(&mut names, h.clone())?;
            }
        }
    }
    Ok(())
}
/// The same planning and validation drives inspection, provenance and emission.
pub(crate) struct NodeGeneration<'a> {
    schema: &'a SemanticModel,
    nodes: &'a [Node],
    pub(crate) codecs: CodecPlan<'a>,
    c_model: crate::codegen::plan::CModel<'a>,
    capacities: Vec<Capacity>,
}

impl<'a> NodeGeneration<'a> {
    pub(crate) fn new(
        schema: &'a SemanticModel,
        nodes: &'a [Node],
        module: &str,
    ) -> Result<Self, NodeError> {
        check_names(schema, nodes)?;
        let codecs = crate::codegen::node_codecs(schema, nodes)
            .map_err(|e| crate::node::error(e.to_string()))?;
        let c_model = crate::codegen::plan::CModel::from_codecs(schema, module, &codecs)
            .map_err(|e| crate::node::error(e.to_string()))?;
        let capacities = nodes
            .iter()
            .map(|n| n.capacities(schema))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            schema,
            nodes,
            codecs,
            c_model,
            capacities,
        })
    }

    pub(crate) fn entries(&self) -> Vec<NodeManifestEntry<'a>> {
        self.nodes
            .iter()
            .zip(&self.capacities)
            .map(|(n, &cap)| NodeManifestEntry::new(n, cap))
            .collect()
    }
}

/// Validate a build selection without emitting artifacts.
pub fn validate_selection(
    schema: &SemanticModel,
    nodes: &[Node],
    module: &str,
) -> Result<(), NodeError> {
    NodeGeneration::new(schema, nodes, module).map(|_| ())
}

pub fn generate_node_c(
    schema: &SemanticModel,
    nodes: &[Node],
    module: &str,
) -> Result<GeneratedNodeC, NodeError> {
    generate_node_c_with_pruning(schema, nodes, module, true)
}
pub fn generate_node_c_with_pruning(
    schema: &SemanticModel,
    nodes: &[Node],
    module: &str,
    prune: bool,
) -> Result<GeneratedNodeC, NodeError> {
    Ok(NodeGeneration::new(schema, nodes, module)?.emit(prune))
}

impl NodeGeneration<'_> {
    pub(crate) fn emit(&self, prune: bool) -> GeneratedNodeC {
        let (schema, nodes, module) = (self.schema, self.nodes, &self.c_model.module);
        let (mut header, mut source) = crate::codegen::emit_node_codecs(
            schema,
            nodes,
            &self.c_model,
            prune && !nodes.is_empty(),
            &self.codecs,
        );
        header.nodes = !nodes.is_empty();
        source.push_str("\n#include <limits.h>\n");
        local::emit_routes(&mut source, schema, nodes);
        for (n, &cap) in nodes.iter().zip(&self.capacities) {
            let view = view::NodeView::new(schema, n, cap);
            header
                .declarations
                .push_str(&crate::template::render("node.h.in", &view));
            source.push_str(&crate::template::render("node.c.in", &view));
        }
        let mut files = BTreeMap::from([
            (format!("{module}.h"), header.render()),
            (format!("{module}.c"), source),
        ]);
        let artifacts = files
            .iter()
            .map(|(path, c)| ManifestArtifact {
                path,
                contents: c.as_bytes(),
            })
            .collect::<Vec<_>>();
        let manifest = crate::manifest::codegen_manifest(
            module,
            schema,
            if nodes.len() == 1 {
                Some(crate::node_identity(&nodes[0]))
            } else {
                None
            },
            &artifacts,
            &self.codecs,
            Some(&self.entries()),
        );
        files.insert(format!("{module}_manifest.json"), manifest);
        GeneratedNodeC { files }
    }
}
fn rx_routes(n: &Node) -> BTreeMap<u16, u8> {
    let mut routes = BTreeMap::new();
    let mut add = |id, mask| *routes.entry(id).or_default() |= mask;
    for r in &n.recv_routes {
        add(r.message_id, 1);
    }
    for r in &n.serves {
        add(r.request_id, 1 << 1);
    }
    for r in &n.calls {
        add(r.response_id, (1 << 2) | (1 << 3));
    }
    if n.lease_ms > 0 {
        let ops: &[u16] = match n.session_role.expect("validated session role") {
            SessionRole::Server => &[1, 2, 4],
            SessionRole::Client => &[2, 3, 4, 5],
        };
        for &op in ops {
            add(op, 1 << 4);
        }
    }
    routes
}
