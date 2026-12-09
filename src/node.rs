// SPDX-License-Identifier: Apache-2.0
//! Validated local node capabilities, separate from message wire identities.
use crate::{
    ast::{Cardinality, RouteKind, Schema},
    codec_plan::{CodecPlan, CodecProfile},
    codegen::is_c_keyword,
    semantic::{MessageSymbol, ResolvedType, SemanticModel, Symbol},
};
use miette::Diagnostic;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Framing {
    #[default]
    Native,
    CobsCrc16,
    Length16,
    Length16Crc16,
}
impl Framing {
    pub fn parse(value: &str) -> Result<Self, NodeError> {
        match value {
            "native" => Ok(Self::Native),
            "cobs_crc16" => Ok(Self::CobsCrc16),
            "length16_crc16" => Ok(Self::Length16Crc16),
            "length16" => Ok(Self::Length16),
            _ => Err(error(
                "framing must be native, cobs_crc16, length16, or length16_crc16",
            )),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::CobsCrc16 => "cobs_crc16",
            Self::Length16 => "length16",
            Self::Length16Crc16 => "length16_crc16",
        }
    }
    pub fn bound(self, canonical: u64) -> u64 {
        match self {
            Self::Native => canonical,
            Self::CobsCrc16 => canonical + 4 + (canonical + 2) / 254,
            Self::Length16 => canonical + 2,
            Self::Length16Crc16 => canonical + 4,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MsgPolicy {
    #[default]
    Block,
    Overwrite,
}
impl MsgPolicy {
    pub fn parse(value: &str) -> Result<Self, NodeError> {
        match value {
            "block" => Ok(Self::Block),
            "overwrite" => Ok(Self::Overwrite),
            _ => Err(error("msg_policy must be block or overwrite")),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Overwrite => "overwrite",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TxPriority {
    #[default]
    Fifo,
    RpcFirst,
}
impl TxPriority {
    pub fn parse(value: &str) -> Result<Self, NodeError> {
        match value {
            "fifo" => Ok(Self::Fifo),
            "rpc_first" => Ok(Self::RpcFirst),
            _ => Err(error("tx_priority must be fifo or rpc_first")),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Fifo => "fifo",
            Self::RpcFirst => "rpc_first",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Handlers {
    #[default]
    Static,
    Dynamic,
}
impl Handlers {
    pub fn name(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Dynamic => "dynamic",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionRole {
    Client,
    Server,
}
impl SessionRole {
    pub fn name(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessageRoute {
    pub message_name: String,
    pub message_id: u16,
    pub codec: CodecProfile,
    pub handler: Option<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RpcRoute {
    pub name: String,
    pub request_name: String,
    pub request_id: u16,
    pub response_name: String,
    pub response_id: u16,
    pub handler: Option<String>,
}
impl RpcRoute {
    pub fn metadata_size(&self) -> u64 {
        8
    }
    pub fn minimum_response_size(&self) -> u64 {
        12
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    pub name: String,
    pub framing: Framing,
    pub handlers: Handlers,
    pub timeout_ms: u32,
    pub lease_ms: u32,
    pub session_role: Option<SessionRole>,
    pub on_session_open: Option<String>,
    pub on_session_close: Option<String>,
    pub rx_slots: u8,
    pub rx_unit_align: u16,
    pub tx_msg_slots: u8,
    pub msg_policy: MsgPolicy,
    pub tx_priority: TxPriority,
    pub max_payload: u16,
    pub max_route_id: u16,
    pub send_routes: Vec<MessageRoute>,
    pub recv_routes: Vec<MessageRoute>,
    pub calls: Vec<RpcRoute>,
    pub serves: Vec<RpcRoute>,
}
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Capacity {
    pub request: u64,
    pub reply: u64,
    pub message: u64,
    pub rx: u64,
    pub tx: u64,
    pub rx_wire: u64,
    pub tx_wire: u64,
    pub rx_unit_size: u16,
}
impl Node {
    pub(crate) fn capacities(&self, model: &SemanticModel) -> Result<Capacity, NodeError> {
        if !matches!(self.tx_msg_slots, 1 | 2 | 4)
            || !(1..=2048).contains(&self.max_payload)
            || self.max_route_id == 0
        {
            return Err(error("invalid tx_msg_slots, max_payload or max_route_id"));
        }
        if (!self.calls.is_empty() || !self.serves.is_empty()) && self.max_payload < 12 {
            return Err(error(
                "RPC requires at least 12 bytes of post-header payload (max_payload)",
            ));
        }
        let check_id = |id| {
            if id > self.max_route_id {
                Err(error(format!(
                    "node {}: route ID {id} exceeds max_route_id {}",
                    self.name, self.max_route_id
                )))
            } else {
                Ok(())
            }
        };
        if self.lease_ms > 0 {
            // The server sends REJECT (5); the client receives it.
            check_id(5)?;
        }
        let mut c = Capacity::default();
        for r in &self.calls {
            check_id(r.request_id)?;
            check_id(r.response_id)?;
            c.request = c
                .request
                .max(body(model, r.request_id, CodecProfile::SchemaV1, false)? + 12);
            c.rx =
                c.rx.max((body(model, r.response_id, CodecProfile::SchemaV1, true)? + 12).max(16));
        }
        for r in &self.serves {
            check_id(r.request_id)?;
            check_id(r.response_id)?;
            c.reply = c
                .reply
                .max((body(model, r.response_id, CodecProfile::SchemaV1, false)? + 12).max(16));
            c.rx =
                c.rx.max(body(model, r.request_id, CodecProfile::SchemaV1, true)? + 12);
        }
        for r in &self.send_routes {
            check_id(r.message_id)?;
            c.message = c
                .message
                .max(body(model, r.message_id, r.codec, false)? + 4);
        }
        for r in &self.recv_routes {
            check_id(r.message_id)?;
            c.rx = c.rx.max(body(model, r.message_id, r.codec, true)? + 4);
        }
        let minimum_frame = if self.lease_ms > 0 { 12 } else { 4 };
        c.tx = c.request.max(c.reply).max(c.message).max(minimum_frame);
        c.rx = c.rx.max(minimum_frame);
        let payload = c.tx.max(c.rx) - 4;
        if payload > u64::from(self.max_payload) {
            return Err(error(format!(
                "node {} requires {payload} bytes of post-header payload; max_payload is {}",
                self.name, self.max_payload
            )));
        }
        c.rx_wire = self.framing.bound(c.rx);
        c.tx_wire = self.framing.bound(c.tx);
        let minimum = c.rx_wire + 1;
        let rx_unit_size = if self.rx_unit_align > 1 {
            minimum.next_multiple_of(u64::from(self.rx_unit_align))
        } else {
            minimum
        };
        c.rx_unit_size = u16::try_from(rx_unit_size)
            .map_err(|_| NodeError(format!("RX unit size {rx_unit_size} exceeds 65535 bytes")))?;
        Ok(c)
    }

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            framing: Framing::Native,
            handlers: Handlers::Static,
            timeout_ms: 500,
            lease_ms: 0,
            session_role: None,
            on_session_open: None,
            on_session_close: None,
            rx_slots: 2,
            rx_unit_align: 1,
            tx_msg_slots: 1,
            msg_policy: MsgPolicy::Block,
            tx_priority: TxPriority::Fifo,
            max_payload: 2048,
            max_route_id: u16::MAX,
            send_routes: Vec::new(),
            recv_routes: Vec::new(),
            calls: Vec::new(),
            serves: Vec::new(),
        }
    }
    pub fn has_rpc_client(&self) -> bool {
        !self.calls.is_empty()
    }
    pub fn has_rpc_server(&self) -> bool {
        !self.serves.is_empty()
    }
    pub fn apply_overrides(
        &mut self,
        framing: Option<Framing>,
        rx_slots: Option<u8>,
        rx_unit_align: Option<u16>,
    ) {
        self.framing = framing.unwrap_or(self.framing);
        self.rx_slots = rx_slots.unwrap_or(self.rx_slots);
        self.rx_unit_align = rx_unit_align.unwrap_or(self.rx_unit_align);
    }
}
#[derive(Clone, Debug, Diagnostic, Error, Eq, PartialEq)]
#[error("node: {0}")]
#[diagnostic(code(wlc::node))]
pub struct NodeError(pub String);
fn error(s: impl Into<String>) -> NodeError {
    NodeError(s.into())
}
pub fn parse_rx_slots(value: &str) -> Result<u8, NodeError> {
    match value.parse() {
        Ok(slots @ (2 | 4 | 8)) => Ok(slots),
        _ => Err(error("rx_slots must be 2, 4, or 8")),
    }
}
pub fn parse_rx_unit_align(value: &str) -> Result<u16, NodeError> {
    match value.parse() {
        Ok(align @ (1 | 32 | 64 | 512)) => Ok(align),
        _ => Err(error("rx_unit_align must be 1, 32, 64, or 512")),
    }
}
pub fn parse_tx_msg_slots(value: &str) -> Result<u8, NodeError> {
    match value.parse() {
        Ok(slots @ (1 | 2 | 4)) => Ok(slots),
        _ => Err(error("tx_msg_slots must be 1, 2, or 4")),
    }
}
pub fn parse_max_payload(value: &str) -> Result<u16, NodeError> {
    match value.parse() {
        Ok(n @ 1..=2048) => Ok(n),
        _ => Err(error("max_payload must be in 1..=2048")),
    }
}
pub fn parse_max_route_id(value: &str) -> Result<u16, NodeError> {
    match value.parse() {
        Ok(n @ 1..=u16::MAX) => Ok(n),
        _ => Err(error("max_route_id must be in 1..=65535")),
    }
}
fn validate_handler(h: &str) -> Result<(), NodeError> {
    if is_c_keyword(h)
        || !h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !h.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || h.starts_with("wl_")
    {
        return Err(error(format!("invalid or reserved C handler `{h}`")));
    }
    Ok(())
}
fn milliseconds(key: &str, value: &str) -> Result<u32, NodeError> {
    value
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=i32::MAX as u32).contains(n))
        .ok_or_else(|| error(format!("{key} must be in 1..=2147483647")))
}
fn codec(s: &str) -> Result<CodecProfile, NodeError> {
    match s {
        "schema_v1" => Ok(CodecProfile::SchemaV1),
        "positional_v1" => Ok(CodecProfile::PositionalV1),
        _ => Err(error(format!("unknown codec `{s}`"))),
    }
}
fn message<'a>(model: &'a SemanticModel, name: &str) -> Result<&'a MessageSymbol, NodeError> {
    model
        .declarations
        .iter()
        .find_map(|s| match s {
            Symbol::Message(m) if m.name == name => Some(m),
            _ => None,
        })
        .ok_or_else(|| error(format!("unknown message `{name}`")))
}
fn has_repeated(model: &SemanticModel, m: &MessageSymbol) -> bool {
    m.fields.iter().any(|f|matches!(f.cardinality,Cardinality::Repeated)||matches!(&f.ty,ResolvedType::Message{name,..} if has_repeated(model,message(model,name).expect("resolved child"))))
}
fn body(
    model: &SemanticModel,
    id: u16,
    codec: CodecProfile,
    receive: bool,
) -> Result<u64, NodeError> {
    let plan = CodecPlan::selected(model, codec, [id]).map_err(|e| error(e.to_string()))?;
    let entry = &plan.messages[&id];
    let name = &entry.message.name;
    let maximum = entry
        .max_encoded_size
        .ok_or_else(|| error(format!("message `{name}` requires a finite encoded bound")))?;
    if maximum > 2048 {
        return Err(error(format!(
            "message `{name}` exceeds the 2048-byte payload / 2052-byte frame limit"
        )));
    }
    if receive && has_repeated(model, entry.message) {
        return Err(error(format!(
            "received message `{name}` requires caller-owned repeated backing"
        )));
    }
    Ok(maximum)
}
pub fn analyze_nodes(ast: &Schema, model: &SemanticModel) -> Result<Vec<Node>, NodeError> {
    let mut signatures = BTreeMap::<String, (String, String)>::new();
    for rpc in &ast.rpcs {
        if signatures
            .insert(
                rpc.name.value.clone(),
                (rpc.request.value.clone(), rpc.response.value.clone()),
            )
            .is_some()
        {
            return Err(error(format!("duplicate RPC `{}`", rpc.name.value)));
        }
    }
    for node in &ast.nodes {
        for route in &node.routes {
            if let Some((req, resp)) = &route.signature {
                let signature = (req.value.clone(), resp.value.clone());
                if let Some(previous) =
                    signatures.insert(route.name.value.clone(), signature.clone())
                    && previous != signature
                {
                    return Err(error(format!(
                        "conflicting RPC signature `{}`",
                        route.name.value
                    )));
                }
            }
        }
    }
    for (name, (req, resp)) in &signatures {
        let req = message(model, req)?;
        let resp = message(model, resp)?;
        if req.id == resp.id {
            return Err(error(format!(
                "RPC `{name}` request and response must differ"
            )));
        }
    }
    let mut nodes = Vec::new();
    let mut names = BTreeSet::new();
    for declaration in &ast.nodes {
        let name = crate::codegen::type_name(&declaration.name.value);
        if !names.insert(name.clone()) {
            return Err(error(format!(
                "node names collide after C normalization: `{name}`"
            )));
        }
        let mut node = Node::new(name);
        let mut default_codec = CodecProfile::SchemaV1;
        let mut settings = BTreeSet::new();
        for (key, value) in &declaration.settings {
            if !settings.insert(&key.value) {
                return Err(error(format!("duplicate node setting `{}`", key.value)));
            }
            match (key.value.as_str(), value.value.as_str()) {
                ("framing", value) => node.framing = Framing::parse(value)?,
                ("handlers", "static") => node.handlers = Handlers::Static,
                ("handlers", "dynamic") => node.handlers = Handlers::Dynamic,
                ("codec", value) => default_codec = codec(value)?,
                ("tx_msg_slots", value) => node.tx_msg_slots = parse_tx_msg_slots(value)?,
                ("msg_policy", value) => node.msg_policy = MsgPolicy::parse(value)?,
                ("tx_priority", value) => node.tx_priority = TxPriority::parse(value)?,
                ("max_payload", value) => node.max_payload = parse_max_payload(value)?,
                ("max_route_id", value) => node.max_route_id = parse_max_route_id(value)?,
                ("rx_slots", value) => node.rx_slots = parse_rx_slots(value)?,
                ("rx_unit_align", value) => node.rx_unit_align = parse_rx_unit_align(value)?,
                ("timeout_ms", value) => node.timeout_ms = milliseconds("timeout_ms", value)?,
                ("lease_ms", value) => node.lease_ms = milliseconds("lease_ms", value)?,
                ("session_role", value) => {
                    node.session_role = Some(match value {
                        "client" => SessionRole::Client,
                        "server" => SessionRole::Server,
                        _ => return Err(error("session_role must be client or server")),
                    })
                }
                (key @ ("on_session_open" | "on_session_close"), value) => {
                    validate_handler(value)?;
                    if key == "on_session_open" {
                        node.on_session_open = Some(value.into());
                    } else {
                        node.on_session_close = Some(value.into());
                    }
                }
                _ => {
                    return Err(error(format!(
                        "invalid node setting {} = {}",
                        key.value, value.value
                    )));
                }
            }
        }
        let mut seen = BTreeSet::new();
        let mut ordinary = BTreeSet::new();
        let mut rpc_ids = BTreeMap::<u16, String>::new();
        for route in &declaration.routes {
            let handler = route.handler.as_ref().map(|h| h.value.clone());
            if let Some(h) = &handler {
                validate_handler(h)?;
            }
            if node.handlers == Handlers::Dynamic
                && handler.is_some()
                && matches!(route.kind, RouteKind::Recv | RouteKind::Serve)
            {
                return Err(error(
                    "dynamic recv/serve handlers are supplied at init; omit = symbol",
                ));
            }
            let key = (format!("{:?}", route.kind), route.name.value.clone());
            if !seen.insert(key) {
                return Err(error(format!(
                    "duplicate {:?} route `{}`",
                    route.kind, route.name.value
                )));
            }
            match route.kind {
                RouteKind::Send | RouteKind::Recv => {
                    let m = message(model, &route.name.value)?;
                    let c = route
                        .codec
                        .as_ref()
                        .map(|v| codec(&v.value))
                        .transpose()?
                        .unwrap_or(default_codec);
                    ordinary.insert(m.id);
                    let r = MessageRoute {
                        message_name: m.name.clone(),
                        message_id: m.id,
                        codec: c,
                        handler,
                    };
                    if route.kind == RouteKind::Send {
                        node.send_routes.push(r)
                    } else {
                        node.recv_routes.push(r)
                    }
                }
                RouteKind::Call | RouteKind::Serve => {
                    let (request, response) =
                        signatures.get(&route.name.value).ok_or_else(|| {
                            error(format!(
                                "unknown RPC `{}`; declare its signature",
                                route.name.value
                            ))
                        })?;
                    let req = message(model, request)?;
                    let resp = message(model, response)?;
                    for id in [req.id, resp.id] {
                        if let Some(other) = rpc_ids.insert(id, route.name.value.clone())
                            && other != route.name.value
                        {
                            return Err(error(format!(
                                "RPC `{}` shares message ID {id} with `{other}`",
                                route.name.value
                            )));
                        }
                    }
                    let r = RpcRoute {
                        name: route.name.value.clone(),
                        request_name: req.name.clone(),
                        request_id: req.id,
                        response_name: resp.name.clone(),
                        response_id: resp.id,
                        handler,
                    };
                    if route.kind == RouteKind::Call {
                        node.calls.push(r)
                    } else {
                        node.serves.push(r)
                    }
                }
            }
        }
        if ordinary.iter().any(|id| rpc_ids.contains_key(id)) {
            return Err(error(
                "RPC messages cannot also be ordinary send/recv routes in the same node",
            ));
        }
        let has_hooks = node.on_session_open.is_some() || node.on_session_close.is_some();
        if node.lease_ms == 0 {
            if node.session_role.is_some() || has_hooks {
                return Err(error("session_role and session handlers require lease_ms"));
            }
        } else {
            if has_hooks && node.handlers == Handlers::Dynamic {
                return Err(error(format!(
                    "dynamic session handlers are supplied in {}_handlers_t; omit = symbol",
                    node.name
                )));
            }
            let role = match (
                node.session_role,
                node.has_rpc_client(),
                node.has_rpc_server(),
            ) {
                (Some(role), _, _) => role,
                (None, true, false) => SessionRole::Client,
                (None, false, true) => SessionRole::Server,
                _ => {
                    return Err(error(
                        "lease_ms requires session_role = client or server when RPC direction does not uniquely determine the role",
                    ));
                }
            };
            node.session_role = Some(role);
            if role == SessionRole::Server
                && node.handlers == Handlers::Static
                && node.on_session_close.is_none()
            {
                node.on_session_close = Some(format!("{}_on_session_close", node.name));
            }
        }
        node.send_routes.sort_by_key(|r| r.message_id);
        node.recv_routes.sort_by_key(|r| r.message_id);
        node.calls.sort_by(|a, b| a.name.cmp(&b.name));
        node.serves.sort_by(|a, b| a.name.cmp(&b.name));
        node.capacities(model)?;
        nodes.push(node);
    }
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes)
}

pub fn select_nodes(nodes: &[Node], name: Option<&str>, all: bool) -> Result<Vec<Node>, NodeError> {
    if all && name.is_some() {
        return Err(error("--node and --all-nodes are mutually exclusive"));
    }
    if let Some(name) = name {
        return nodes
            .iter()
            .find(|n| n.name == crate::codegen::type_name(name))
            .map(|n| vec![n.clone()])
            .ok_or_else(|| error(format!("unknown node `{name}`")));
    }
    if nodes.len() > 1 && !all {
        return Err(error(
            "multiple nodes: specify --node <name> or --all-nodes",
        ));
    }
    Ok(nodes.to_vec())
}

pub fn sdk_node(
    ast: &Schema,
    model: &SemanticModel,
    nodes: &[Node],
    name: Option<&str>,
) -> Result<Node, NodeError> {
    if let Some(name) = name {
        return select_nodes(nodes, Some(name), false).map(|mut n| n.remove(0));
    }
    let clients: Vec<_> = nodes
        .iter()
        .filter(|n| {
            !n.calls.is_empty()
                || (n.serves.is_empty()
                    && n.session_role != Some(SessionRole::Server)
                    && (!n.send_routes.is_empty() || !n.recv_routes.is_empty()))
        })
        .collect();
    match clients.as_slice() {
        [node] => Ok((*node).clone()),
        [] => {
            if ast.rpcs.is_empty() {
                return Err(error(
                    "SDK requires a client node or top-level RPC declarations",
                ));
            }
            let mut node = Node::new("client");
            let mut used = BTreeSet::new();
            for rpc in &ast.rpcs {
                let req = message(model, &rpc.request.value)?;
                let resp = message(model, &rpc.response.value)?;
                if !used.insert(req.id) || !used.insert(resp.id) {
                    return Err(error(
                        "synthesized SDK client has conflicting RPC message IDs",
                    ));
                }
                node.calls.push(RpcRoute {
                    name: rpc.name.value.clone(),
                    request_name: req.name.clone(),
                    request_id: req.id,
                    response_name: resp.name.clone(),
                    response_id: resp.id,
                    handler: None,
                });
            }
            node.calls.sort_by(|a, b| a.name.cmp(&b.name));
            node.capacities(model)?;
            Ok(node)
        }
        _ => Err(error("multiple client nodes: specify --node <name>")),
    }
}
