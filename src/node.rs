// SPDX-License-Identifier: ISC
//! Validated local node capabilities, separate from message wire identities.
use crate::{
    ast::{Cardinality, NodeDeclaration, NodeSettingValue, RouteKind, Schema, Span, Spanned},
    codec_plan::{CodecPlan, CodecProfile},
    codegen::is_c_keyword,
    semantic::{MessageSymbol, ResolvedType, SemanticModel, Symbol},
};
use clap::ValueEnum;
use miette::Diagnostic;
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

// Each spelling is part of the schema, CLI, JSON and identity contracts.
macro_rules! node_enum {
    ($(#[$attr:meta])* $name:ident { $($(#[$variant_attr:meta])* $variant:ident => $word:literal),* }) => {
        $(#[$attr])*
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, ValueEnum, serde::Serialize)]
        pub enum $name {
            $( $(#[$variant_attr])* #[value(name = $word)] #[serde(rename = $word)] $variant, )*
        }
        impl $name {
            pub fn name(self) -> &'static str { match self { $(Self::$variant => $word,)* } }
            pub fn parse(value: &str) -> Result<Self, NodeError> {
                Self::from_str(value, false).map_err(|_| error(format!(
                    "invalid {} `{value}`; expected {}", stringify!($name), [$($word),*].join(", ")
                )))
            }
        }
    };
}

node_enum!(#[derive(Default)] Framing { #[default] Native => "native", CobsCrc16 => "cobs_crc16", Length16 => "length16", Length16Crc16 => "length16_crc16" });
node_enum!(#[derive(Default)] MsgPolicy { #[default] Block => "block", Overwrite => "overwrite" });
node_enum!(#[derive(Default)] TxPriority { #[default] Fifo => "fifo", RpcFirst => "rpc_first" });
node_enum!(#[derive(Default)] Handlers { #[default] Static => "static", Dynamic => "dynamic" });
node_enum!(SessionRole { Client => "client", Server => "server" });

impl Framing {
    pub fn bound(self, canonical: u64) -> u64 {
        match self {
            Self::Native => canonical,
            Self::CobsCrc16 => canonical + 4 + (canonical + 2) / 254,
            Self::Length16 => canonical + 2,
            Self::Length16Crc16 => canonical + 4,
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
    pub tx_reply_slots: u8,
    pub msg_policy: MsgPolicy,
    pub tx_priority: TxPriority,
    pub max_payload: u16,
    pub max_route_id: u16,
    pub send_routes: Vec<MessageRoute>,
    pub recv_routes: Vec<MessageRoute>,
    pub calls: Vec<RpcRoute>,
    pub serves: Vec<RpcRoute>,
}
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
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
        if !matches!(self.tx_reply_slots, 1 | 3) {
            return Err(error("tx_reply_slots must be 1 or 3"));
        }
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
            .map_err(|_| error(format!("RX unit size {rx_unit_size} exceeds 65535 bytes")))?;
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
            tx_reply_slots: 3,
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
#[error("node: {message}")]
#[diagnostic(code(wlc::node))]
pub struct NodeError {
    pub message: String,
    pub span: Option<Span>,
    #[label("{message}")]
    source_span: Option<miette::SourceSpan>,
}
impl NodeError {
    pub(crate) fn at(mut self, span: Span) -> Self {
        if self.span.is_none() {
            self.span = Some(span);
            self.source_span = Some((span.offset, span.length).into());
        }
        self
    }
}
pub(crate) fn error(message: impl Into<String>) -> NodeError {
    NodeError {
        message: message.into(),
        span: None,
        source_span: None,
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
fn rx_slots(n: Option<u64>) -> Result<u8, NodeError> {
    match n {
        Some(n @ (2 | 4 | 8)) => Ok(n as u8),
        _ => Err(error("rx_slots must be 2, 4, or 8")),
    }
}
pub fn parse_rx_slots(value: &str) -> Result<u8, NodeError> {
    rx_slots(value.parse().ok())
}
fn rx_unit_align(n: Option<u64>) -> Result<u16, NodeError> {
    match n {
        Some(n @ (1 | 32 | 64 | 512)) => Ok(n as u16),
        _ => Err(error("rx_unit_align must be 1, 32, 64, or 512")),
    }
}
pub fn parse_rx_unit_align(value: &str) -> Result<u16, NodeError> {
    rx_unit_align(value.parse().ok())
}
fn tx_msg_slots(n: Option<u64>) -> Result<u8, NodeError> {
    match n {
        Some(n @ (1 | 2 | 4)) => Ok(n as u8),
        _ => Err(error("tx_msg_slots must be 1, 2, or 4")),
    }
}
pub fn parse_tx_msg_slots(value: &str) -> Result<u8, NodeError> {
    tx_msg_slots(value.parse().ok())
}
fn tx_reply_slots(n: Option<u64>) -> Result<u8, NodeError> {
    match n {
        Some(n @ (1 | 3)) => Ok(n as u8),
        _ => Err(error("tx_reply_slots must be 1 or 3")),
    }
}
pub fn parse_tx_reply_slots(value: &str) -> Result<u8, NodeError> {
    tx_reply_slots(value.parse().ok())
}
fn max_payload(n: Option<u64>) -> Result<u16, NodeError> {
    match n {
        Some(n @ 1..=2048) => Ok(n as u16),
        _ => Err(error("max_payload must be in 1..=2048")),
    }
}
pub fn parse_max_payload(value: &str) -> Result<u16, NodeError> {
    max_payload(value.parse().ok())
}
fn max_route_id(n: Option<u64>) -> Result<u16, NodeError> {
    match n {
        Some(n @ 1..=65535) => Ok(n as u16),
        _ => Err(error("max_route_id must be in 1..=65535")),
    }
}
pub fn parse_max_route_id(value: &str) -> Result<u16, NodeError> {
    max_route_id(value.parse().ok())
}
fn milliseconds(key: &str, n: Option<u64>) -> Result<u32, NodeError> {
    n.filter(|n| (1..=i32::MAX as u64).contains(n))
        .map(|n| n as u32)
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
    let mut signatures = BTreeMap::new();
    for rpc in &ast.rpcs {
        if signatures
            .insert(rpc.name.value.as_str(), (&rpc.request, &rpc.response))
            .is_some()
        {
            return Err(error(format!("duplicate RPC `{}`", rpc.name.value)).at(rpc.name.span));
        }
    }
    for node in &ast.nodes {
        for route in &node.routes {
            let Some((req, resp)) = &route.signature else {
                continue;
            };
            if signatures
                .insert(&route.name.value, (req, resp))
                .is_some_and(|(a, b)| a.value != req.value || b.value != resp.value)
            {
                return Err(
                    error(format!("conflicting RPC signature `{}`", route.name.value))
                        .at(route.name.span),
                );
            }
        }
    }
    for (name, (req, resp)) in &signatures {
        let request = message(model, &req.value).map_err(|e| e.at(req.span))?;
        let response = message(model, &resp.value).map_err(|e| e.at(resp.span))?;
        if request.id == response.id {
            return Err(
                error(format!("RPC `{name}` request and response must differ")).at(resp.span),
            );
        }
    }
    let mut nodes = Vec::new();
    let mut names = BTreeSet::new();
    for declaration in &ast.nodes {
        let name = crate::codegen::type_name(&declaration.name.value);
        if !names.insert(name.clone()) {
            return Err(error(format!(
                "node names collide after C normalization: `{name}`"
            ))
            .at(declaration.name.span));
        }
        nodes.push(
            analyze_node(declaration, name, model, &signatures)
                .map_err(|e| e.at(declaration.name.span))?,
        );
    }
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes)
}

fn analyze_node(
    declaration: &NodeDeclaration,
    name: String,
    model: &SemanticModel,
    signatures: &BTreeMap<&str, (&Spanned<String>, &Spanned<String>)>,
) -> Result<Node, NodeError> {
    let mut node = Node::new(name);
    let mut default_codec = CodecProfile::SchemaV1;
    let mut settings = BTreeSet::new();
    for (key, value) in &declaration.settings {
        if !settings.insert(&key.value) {
            return Err(error(format!("duplicate node setting `{}`", key.value)).at(key.span));
        }
        let key = key.value.as_str();
        let word = || match &value.value {
            NodeSettingValue::Identifier(word) => Ok(word.as_str()),
            _ => Err(error(format!("{key} requires an identifier")).at(value.span)),
        };
        let number = match value.value {
            NodeSettingValue::Integer(n) => n.as_u64(),
            _ => None,
        };
        let at = |e: NodeError| e.at(value.span);
        match key {
            "framing" => node.framing = Framing::parse(word()?).map_err(at)?,
            "handlers" => node.handlers = Handlers::parse(word()?).map_err(at)?,
            "codec" => default_codec = codec(word()?).map_err(at)?,
            "msg_policy" => node.msg_policy = MsgPolicy::parse(word()?).map_err(at)?,
            "tx_priority" => node.tx_priority = TxPriority::parse(word()?).map_err(at)?,
            "session_role" => node.session_role = Some(SessionRole::parse(word()?).map_err(at)?),
            "tx_reply_slots" => node.tx_reply_slots = tx_reply_slots(number).map_err(at)?,
            "tx_msg_slots" => node.tx_msg_slots = tx_msg_slots(number).map_err(at)?,
            "max_payload" => node.max_payload = max_payload(number).map_err(at)?,
            "max_route_id" => node.max_route_id = max_route_id(number).map_err(at)?,
            "rx_slots" => node.rx_slots = rx_slots(number).map_err(at)?,
            "rx_unit_align" => node.rx_unit_align = rx_unit_align(number).map_err(at)?,
            "timeout_ms" => node.timeout_ms = milliseconds(key, number).map_err(at)?,
            "lease_ms" => node.lease_ms = milliseconds(key, number).map_err(at)?,
            "on_session_open" | "on_session_close" => {
                let handler = word()?;
                validate_handler(handler).map_err(at)?;
                if key == "on_session_open" {
                    node.on_session_open = Some(handler.into());
                } else {
                    node.on_session_close = Some(handler.into());
                }
            }
            _ => return Err(error(format!("invalid node setting {key}")).at(value.span)),
        }
    }
    let mut seen = BTreeSet::new();
    let mut ordinary = BTreeSet::new();
    let mut rpc_ids = BTreeMap::<u16, String>::new();
    for route in &declaration.routes {
        let handler = route.handler.as_ref().map(|h| h.value.clone());
        if let Some(h) = &route.handler {
            validate_handler(&h.value).map_err(|e| e.at(h.span))?;
        }
        if node.handlers == Handlers::Dynamic
            && handler.is_some()
            && matches!(route.kind, RouteKind::Recv | RouteKind::Serve)
        {
            return Err(
                error("dynamic recv/serve handlers are supplied at init; omit = symbol")
                    .at(route.name.span),
            );
        }
        let key = (format!("{:?}", route.kind), route.name.value.clone());
        if !seen.insert(key) {
            return Err(error(format!(
                "duplicate {:?} route `{}`",
                route.kind, route.name.value
            ))
            .at(route.name.span));
        }
        match route.kind {
            RouteKind::Send | RouteKind::Recv => {
                let m = message(model, &route.name.value).map_err(|e| e.at(route.name.span))?;
                let c = route
                    .codec
                    .as_ref()
                    .map(|v| codec(&v.value).map_err(|e| e.at(v.span)))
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
                    signatures.get(route.name.value.as_str()).ok_or_else(|| {
                        error(format!(
                            "unknown RPC `{}`; declare its signature",
                            route.name.value
                        ))
                        .at(route.name.span)
                    })?;
                let req = message(model, &request.value)?;
                let resp = message(model, &response.value)?;
                for id in [req.id, resp.id] {
                    if let Some(other) = rpc_ids
                        .insert(id, route.name.value.clone())
                        .filter(|other| *other != route.name.value)
                    {
                        return Err(error(format!(
                            "RPC `{}` shares message ID {id} with `{other}`",
                            route.name.value
                        ))
                        .at(route.name.span));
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
    Ok(node)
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
                let req = message(model, &rpc.request.value).map_err(|e| e.at(rpc.request.span))?;
                let resp =
                    message(model, &rpc.response.value).map_err(|e| e.at(rpc.response.span))?;
                if !used.insert(req.id) || !used.insert(resp.id) {
                    return Err(
                        error("synthesized SDK client has conflicting RPC message IDs")
                            .at(rpc.name.span),
                    );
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
