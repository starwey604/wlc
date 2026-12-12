// SPDX-License-Identifier: Apache-2.0
//! C names, layout and signatures for one validated node.
use super::{has_tx, message, rx_routes, shortcut};
use crate::{
    SemanticModel,
    codegen::{c_identifier, c_type, local, type_name, upper_snake},
    node::{Capacity, Framing, Handlers, MsgPolicy, Node, RpcRoute, TxPriority},
};
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct NodeView<'a> {
    name: &'a str,
    upper: String,
    capacity: Capacity,
    dynamic: bool,
    tx: bool,
    has_route: bool,
    multi_message: bool,
    aligned: bool,
    overwrite: bool,
    rpc_first: bool,
    rx_slots: u8,
    tx_msg_slots: u8,
    tx_reply_slots: u8,
    tx_slots: Option<String>,
    request_stride: u64,
    reply_stride: u64,
    message_stride: u64,
    stream: Option<Stream>,
    storage: [Storage; 3],
    rx_routes: Vec<(u16, u8)>,
    lease_ms: u32,
    timeout_ms: u32,
    role: Option<String>,
    on_open: Option<&'a str>,
    on_close: Option<&'a str>,
    open_hook: String,
    close_hook: String,
    handler_user: &'static str,
    handler_params: String,
    tx_param: String,
    calls: Vec<Rpc>,
    serves: Vec<Rpc>,
    sends: Vec<Send>,
    recvs: Vec<Recv>,
    binds: Vec<Bind>,
}
#[derive(Serialize)]
struct Stream {
    connector: &'static str,
    framing: &'static str,
}
#[derive(Serialize)]
struct Storage {
    field: &'static str,
    stride_field: &'static str,
    stride: u64,
    pointer: String,
}
impl Storage {
    fn new(field: &'static str, stride_field: &'static str, stride: u64, array: bool) -> Self {
        let pointer = if stride == 0 {
            "NULL".into()
        } else if array {
            format!("&self->{field}[0][0]")
        } else {
            format!("self->{field}")
        };
        Self {
            field,
            stride_field,
            stride,
            pointer,
        }
    }
}
#[derive(Serialize)]
struct Rpc {
    name: String,
    request: String,
    response: String,
    request_id: u16,
    response_id: u16,
    handler: Option<String>,
    callback_param: String,
}
#[derive(Serialize)]
struct Send {
    name: String,
    id: u16,
    shortcut: Vec<Argument>,
}
#[derive(Serialize)]
struct Argument {
    ty: String,
    name: String,
}
#[derive(Serialize)]
struct Recv {
    name: String,
    id: u16,
    handler: String,
    decode: String,
}
#[derive(Serialize)]
struct Bind {
    suffix: String,
    params: String,
    sync: bool,
    explicit: bool,
    write_arg: &'static str,
}

impl<'a> NodeView<'a> {
    pub(super) fn new(schema: &SemanticModel, n: &'a Node, capacity: Capacity) -> Self {
        let name = &n.name;
        let tx = has_tx(n);
        let dynamic = n.handlers == Handlers::Dynamic;
        let stream = match n.framing {
            Framing::Native => None,
            Framing::CobsCrc16 => Some(("cobs_crc16", "WL_NODE_COBS_CRC16")),
            Framing::Length16 => Some(("length16_none", "WL_NODE_LENGTH16")),
            Framing::Length16Crc16 => Some(("length16_crc16", "WL_NODE_LENGTH16_CRC16")),
        }
        .map(|(connector, framing)| Stream { connector, framing });
        let handler = |method: &str, symbol: &Option<String>| {
            if dynamic {
                format!("self->handlers.on_{method}")
            } else {
                symbol
                    .clone()
                    .unwrap_or_else(|| format!("{name}_on_{method}"))
            }
        };
        let hook = |event: &str, symbol: &Option<String>| {
            if dynamic {
                format!("self->handlers.on_session_{event}")
            } else if symbol.is_some() {
                format!("{name}_session_{event}")
            } else {
                "NULL".into()
            }
        };
        let rpc = |r: &RpcRoute, serve: bool| {
            let method = type_name(&r.name);
            let callback_param = if !serve && r.handler.is_none() {
                format!(", {name}_{method}_cb_t callback")
            } else {
                String::new()
            };
            let handler = if serve {
                Some(handler(&method, &r.handler))
            } else {
                r.handler.clone()
            };
            Rpc {
                name: method,
                request: type_name(&r.request_name),
                response: type_name(&r.response_name),
                request_id: r.request_id,
                response_id: r.response_id,
                handler,
                callback_param,
            }
        };
        let request_stride = capacity.request.next_multiple_of(4);
        let reply_stride = capacity.reply.next_multiple_of(4);
        let replies = if n.serves.is_empty() {
            0
        } else {
            n.tx_reply_slots
        };
        let messages = if n.send_routes.is_empty() {
            0
        } else {
            n.tx_msg_slots
        };
        let tx_slots = match (n.calls.is_empty(), replies + messages) {
            (true, 0) => None,
            (true, count) => Some(format!("{count}U")),
            (false, 0) => Some("WL_ENDPOINT_CALLS".into()),
            (false, count) => Some(format!("WL_ENDPOINT_CALLS + {count}U")),
        };
        let multi_message = n.tx_msg_slots > 1 && !n.send_routes.is_empty();
        let message_stride = if multi_message {
            capacity.message.next_multiple_of(4)
        } else {
            capacity.message
        };
        let tx_param = if tx {
            format!(", {name}_tx_write_fn tx_write")
        } else {
            String::new()
        };
        let mut binds = Vec::new();
        for sync in [false, true] {
            for explicit in [false, true] {
                let suffix = format!(
                    "{}{}",
                    if sync { "_sync" } else { "" },
                    if explicit { "_instance" } else { "" }
                );
                let params = format!(
                    "{}{}",
                    if explicit { ", uint32_t instance" } else { "" },
                    if sync {
                        &tx_param
                    } else {
                        ", wl_transport_t *transport"
                    }
                );
                let write_arg = if !tx {
                    ""
                } else if sync {
                    ", tx_write"
                } else {
                    ", NULL"
                };
                binds.push(Bind {
                    suffix,
                    params,
                    sync,
                    explicit,
                    write_arg,
                });
            }
        }
        Self {
            name,
            upper: upper_snake(name),
            capacity,
            tx,
            dynamic,
            multi_message,
            has_route: !n.calls.is_empty() || !n.serves.is_empty() || !n.recv_routes.is_empty(),
            aligned: n.rx_unit_align > 1,
            overwrite: n.msg_policy == MsgPolicy::Overwrite,
            rpc_first: n.tx_priority == TxPriority::RpcFirst,
            rx_slots: n.rx_slots,
            tx_msg_slots: n.tx_msg_slots,
            tx_reply_slots: replies,
            tx_slots,
            request_stride,
            reply_stride,
            message_stride,
            stream,
            storage: [
                Storage::new("requests", "request_stride", request_stride, true),
                Storage::new("replies", "reply_stride", reply_stride, true),
                Storage::new("message", "message_capacity", message_stride, multi_message),
            ],
            rx_routes: rx_routes(n).into_iter().collect(),
            lease_ms: n.lease_ms,
            timeout_ms: n.timeout_ms,
            role: n.session_role.map(|r| r.name().to_ascii_uppercase()),
            on_open: n.on_session_open.as_deref(),
            on_close: n.on_session_close.as_deref(),
            open_hook: hook("open", &n.on_session_open),
            close_hook: hook("close", &n.on_session_close),
            handler_user: if dynamic { "self->node.user" } else { "self" },
            tx_param,
            handler_params: if dynamic {
                format!(", const {name}_handlers_t *handlers, void *user")
            } else {
                String::new()
            },
            calls: n.calls.iter().map(|r| rpc(r, false)).collect(),
            serves: n.serves.iter().map(|r| rpc(r, true)).collect(),
            binds,
            sends: n
                .send_routes
                .iter()
                .map(|r| {
                    let msg = message(schema, r.message_id);
                    let shortcut = if shortcut(msg) {
                        msg.fields
                            .iter()
                            .map(|f| Argument {
                                ty: c_type(&f.ty),
                                name: c_identifier(&f.name),
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    Send {
                        name: type_name(&r.message_name),
                        id: r.message_id,
                        shortcut,
                    }
                })
                .collect(),
            recvs: n
                .recv_routes
                .iter()
                .map(|r| {
                    let name = type_name(&r.message_name);
                    Recv {
                        handler: handler(&name, &r.handler),
                        decode: local::name(&name, r.codec),
                        name,
                        id: r.message_id,
                    }
                })
                .collect(),
        }
    }
}
